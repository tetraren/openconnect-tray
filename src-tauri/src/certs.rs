use crate::models::{
    CertDisplayInfo, CertValidationSummary, ClientCertMode, FetchedCertChain, Profile,
};
use crate::storage;
use anyhow::{anyhow, Context, Result};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use p12_keystore::{KeyStore, KeyStoreEntry};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use url::Url;
use x509_parser::extensions::{GeneralName, ParsedExtension};
use x509_parser::prelude::*;
use zeroize::Zeroizing;

pub struct ExtractedPfx {
    pub fullchain_pem: String,
    pub private_key_pem: Zeroizing<String>,
    pub cert_count: usize,
}

pub fn der_to_pem(label: &str, der: &[u8]) -> String {
    let b64 = B64.encode(der);
    let mut out = String::with_capacity(b64.len() + 80);
    out.push_str("-----BEGIN ");
    out.push_str(label);
    out.push_str("-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or(""));
        out.push('\n');
    }
    out.push_str("-----END ");
    out.push_str(label);
    out.push_str("-----\n");
    out
}

pub fn parse_pem_certs(pem_text: &str) -> Vec<Vec<u8>> {
    let mut certs = Vec::new();
    let mut in_block = false;
    let mut b64_buf = String::new();

    for line in pem_text.lines() {
        let trimmed = line.trim();
        if trimmed == "-----BEGIN CERTIFICATE-----" {
            in_block = true;
            b64_buf.clear();
        } else if trimmed == "-----END CERTIFICATE-----" {
            if in_block {
                if let Ok(der) = B64.decode(&b64_buf) {
                    certs.push(der);
                }
            }
            in_block = false;
            b64_buf.clear();
        } else if in_block {
            b64_buf.push_str(trimmed);
        }
    }
    certs
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

pub fn spki_pin_sha256(cert_der: &[u8]) -> Result<String> {
    let (_, cert) = X509Certificate::from_der(cert_der)
        .map_err(|e| anyhow!("invalid X.509 DER certificate: {}", e))?;
    let mut hasher = Sha256::new();
    hasher.update(cert.public_key().raw);
    Ok(format!("pin-sha256:{}", B64.encode(hasher.finalize())))
}

pub fn inspect_cert_der(cert_der: &[u8], source: &str) -> Result<CertDisplayInfo> {
    let (_, cert) = X509Certificate::from_der(cert_der)
        .map_err(|e| anyhow!("failed to parse X.509 certificate: {}", e))?;

    let subject = cert.subject().to_string();
    let issuer = cert.issuer().to_string();
    let is_self_signed = cert.subject() == cert.issuer();
    let is_ca = cert.is_ca();

    Ok(CertDisplayInfo {
        subject,
        issuer,
        not_before: cert.validity().not_before.to_rfc2822().unwrap_or_else(|_| cert.validity().not_before.to_string()),
        not_after: cert.validity().not_after.to_rfc2822().unwrap_or_else(|_| cert.validity().not_after.to_string()),
        is_ca,
        is_self_signed,
        sha256_fingerprint: sha256_hex(cert_der),
        source: source.to_string(),
    })
}

/// Extracts client certificate chain (leaf + intermediates) and private key from a PKCS#12 (.pfx/.p12) file.
pub fn extract_pfx_to_pem(pfx_bytes: &[u8], password: &str) -> Result<ExtractedPfx> {
    let keystore = KeyStore::from_pkcs12(pfx_bytes, password)
        .map_err(|e| anyhow!("Не удалось расшифровать PFX (проверьте пароль или файл): {}", e))?;

    let mut private_key_der: Option<Zeroizing<Vec<u8>>> = None;
    let mut chain_ders: Vec<Vec<u8>> = Vec::new();
    let mut extra_ca_ders: Vec<Vec<u8>> = Vec::new();

    for (_alias, entry) in keystore.entries() {
        match entry {
            KeyStoreEntry::PrivateKeyChain(pkc) => {
                if private_key_der.is_none() {
                    private_key_der = Some(Zeroizing::new(pkc.key().to_vec()));
                    for c in pkc.chain() {
                        chain_ders.push(c.as_der().to_vec());
                    }
                }
            }
            KeyStoreEntry::Certificate(cert) => {
                extra_ca_ders.push(cert.as_der().to_vec());
            }
            KeyStoreEntry::Secret(_) => {}
        }
    }

    let key_der = private_key_der
        .ok_or_else(|| anyhow!("В PFX-файле не найден приватный ключ клиента"))?;

    // Merge extra CA certs without duplicates (keeping leaf first).
    let mut seen: HashSet<String> = chain_ders.iter().map(|d| sha256_hex(d)).collect();
    for der in extra_ca_ders {
        let fp = sha256_hex(&der);
        if seen.insert(fp) {
            chain_ders.push(der);
        }
    }

    if chain_ders.is_empty() {
        return Err(anyhow!("В PFX-файле не найдены клиентские сертификаты"));
    }

    let mut fullchain_pem = String::new();
    for der in &chain_ders {
        fullchain_pem.push_str(&der_to_pem("CERTIFICATE", der));
    }

    let private_key_pem = Zeroizing::new(der_to_pem("PRIVATE KEY", &key_der));

    Ok(ExtractedPfx {
        fullchain_pem,
        private_key_pem,
        cert_count: chain_ders.len(),
    })
}

/// Capturing TLS verifier that accepts any server cert ONLY during certificate inspection.
#[derive(Debug)]
struct CapturingVerifier {
    captured: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl ServerCertVerifier for CapturingVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let mut guard = self.captured.lock().unwrap();
        guard.push(end_entity.as_ref().to_vec());
        for inter in intermediates {
            guard.push(inter.as_ref().to_vec());
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![
            SignatureScheme::RSA_PKCS1_SHA256,
            SignatureScheme::RSA_PKCS1_SHA384,
            SignatureScheme::RSA_PKCS1_SHA512,
            SignatureScheme::ECDSA_NISTP256_SHA256,
            SignatureScheme::ECDSA_NISTP384_SHA384,
            SignatureScheme::ECDSA_NISTP521_SHA512,
            SignatureScheme::RSA_PSS_SHA256,
            SignatureScheme::RSA_PSS_SHA384,
            SignatureScheme::RSA_PSS_SHA512,
            SignatureScheme::ED25519,
        ]
    }
}

async fn fetch_tls_hop(url_str: &str) -> Result<(Vec<Vec<u8>>, Option<String>)> {
    let url = Url::parse(url_str).with_context(|| format!("Некорректный URL: {}", url_str))?;
    let host = url
        .host_str()
        .ok_or_else(|| anyhow!("URL не содержит имени хоста"))?
        .to_string();
    let port = url.port_or_known_default().unwrap_or(443);

    let captured = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
    let verifier = Arc::new(CapturingVerifier {
        captured: captured.clone(),
    });

    #[allow(deprecated)]
    let config = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();

    let connector = TlsConnector::from(Arc::new(config));
    let addr = format!("{}:{}", host, port);
    let tcp = tokio::time::timeout(std::time::Duration::from_secs(10), TcpStream::connect(&addr))
        .await
        .map_err(|_| anyhow!("Таймаут подключения к {}", addr))?
        .with_context(|| format!("Не удалось подключиться к {}", addr))?;

    let server_name = ServerName::try_from(host.clone())
        .map_err(|_| anyhow!("Некорректное имя сервера для SNI: {}", host))?;

    let mut tls = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        connector.connect(server_name, tcp),
    )
    .await
    .map_err(|_| anyhow!("Таймаут TLS handshake с {}", addr))?
    .with_context(|| format!("Ошибка TLS handshake с {}", addr))?;

    let path_q = if let Some(q) = url.query() {
        format!("{}?{}", url.path(), q)
    } else if url.path().is_empty() {
        "/".to_string()
    } else {
        url.path().to_string()
    };

    let req = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: AnyConnect Windows 4.10\r\nAccept: */*\r\nConnection: close\r\n\r\n",
        path_q, host
    );
    let _ = tls.write_all(req.as_bytes()).await;

    let mut resp_buf = vec![0u8; 4096];
    let n = tokio::time::timeout(std::time::Duration::from_secs(4), tls.read(&mut resp_buf))
        .await
        .ok()
        .and_then(|r| r.ok())
        .unwrap_or(0);

    let mut next_location = None;
    if n > 0 {
        let header_text = String::from_utf8_lossy(&resp_buf[..n]);
        let mut lines = header_text.lines();
        if let Some(status_line) = lines.next() {
            let is_redirect = status_line.contains(" 301 ")
                || status_line.contains(" 302 ")
                || status_line.contains(" 303 ")
                || status_line.contains(" 307 ")
                || status_line.contains(" 308 ");
            if is_redirect {
                for line in lines {
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("location") {
                            let loc = v.trim();
                            if let Ok(joined) = url.join(loc) {
                                if joined.scheme() == "https" {
                                    next_location = Some(joined.to_string());
                                }
                            }
                            break;
                        }
                    }
                }
            }
        }
    }

    let certs = captured.lock().unwrap().clone();
    Ok((certs, next_location))
}

fn extract_aia_ca_issuers(cert_der: &[u8]) -> Vec<String> {
    let mut urls = Vec::new();
    if let Ok((_, cert)) = X509Certificate::from_der(cert_der) {
        for ext in cert.extensions() {
            if let ParsedExtension::AuthorityInfoAccess(aia) = ext.parsed_extension() {
                for desc in &aia.accessdescs {
                    // id-ad-caIssuers = 1.3.6.1.5.5.7.48.2
                    if desc.access_method.to_id_string() == "1.3.6.1.5.5.7.48.2" {
                        if let GeneralName::URI(uri) = desc.access_location {
                            if uri.starts_with("http://") || uri.starts_with("https://") {
                                urls.push(uri.to_string());
                            }
                        }
                    }
                }
            }
        }
    }
    urls
}

#[cfg(windows)]
fn find_issuer_in_windows_store(issuer_raw: &[u8]) -> Vec<Vec<u8>> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Security::Cryptography::{
        CertCloseStore, CertEnumCertificatesInStore, CertOpenSystemStoreW, CERT_CONTEXT,
    };

    let mut found = Vec::new();
    for store_name in ["ROOT", "CA"] {
        let wide: Vec<u16> = OsStr::new(store_name)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let store = match unsafe { CertOpenSystemStoreW(None, PCWSTR(wide.as_ptr())) } {
            Ok(s) if !s.is_invalid() => s,
            _ => continue,
        };

        let mut prev: *const CERT_CONTEXT = std::ptr::null();
        loop {
            let ctx = unsafe { CertEnumCertificatesInStore(store, Some(prev)) };
            if ctx.is_null() {
                break;
            }
            prev = ctx;
            let der = unsafe {
                let c = &*ctx;
                if c.pbCertEncoded.is_null() || c.cbCertEncoded == 0 {
                    continue;
                }
                std::slice::from_raw_parts(c.pbCertEncoded, c.cbCertEncoded as usize).to_vec()
            };
            if let Ok((_, parsed)) = X509Certificate::from_der(&der) {
                if parsed.subject().as_raw() == issuer_raw {
                    found.push(der);
                }
            }
        }

        let _ = unsafe { CertCloseStore(store, 0) };
    }
    found
}

#[cfg(not(windows))]
fn find_issuer_in_windows_store(_issuer_raw: &[u8]) -> Vec<Vec<u8>> {
    Vec::new()
}

/// Downloads server TLS certificate chain (following redirects), resolves missing CA issuers
/// via AIA and Windows Root Store, and saves the resulting CA bundle into `profiles/<id>/certs/server-ca.pem`.
pub async fn fetch_server_certificates(
    root: &Path,
    profile_id: &str,
    server_url: &str,
) -> Result<FetchedCertChain> {
    let mut normalized_url = server_url.trim().to_string();
    if !normalized_url.starts_with("https://") && !normalized_url.starts_with("http://") {
        normalized_url = format!("https://{}", normalized_url);
    }

    let mut redirect_chain = Vec::new();
    let mut current_url = normalized_url.clone();
    let mut collected: Vec<(Vec<u8>, String)> = Vec::new();
    let mut seen_fps: HashSet<String> = HashSet::new();
    let mut warnings = Vec::new();
    let mut first_leaf_pin = String::new();

    for hop in 0..5 {
        redirect_chain.push(current_url.clone());
        match fetch_tls_hop(&current_url).await {
            Ok((certs, next_loc)) => {
                for (idx, der) in certs.into_iter().enumerate() {
                    if hop == 0 && idx == 0 && first_leaf_pin.is_empty() {
                        if let Ok(pin) = spki_pin_sha256(&der) {
                            first_leaf_pin = pin;
                        }
                    }
                    let fp = sha256_hex(&der);
                    if seen_fps.insert(fp) {
                        let src = format!("TLS ({})", current_url);
                        collected.push((der, src));
                    }
                }
                match next_loc {
                    Some(next) if !redirect_chain.contains(&next) => {
                        current_url = next;
                    }
                    _ => break,
                }
            }
            Err(e) => {
                if hop == 0 {
                    return Err(e);
                }
                warnings.push(format!(
                    "Не удалось пройти редирект на {}: {}",
                    current_url, e
                ));
                break;
            }
        }
    }

    if collected.is_empty() {
        return Err(anyhow!("Сервер не предоставил ни одного TLS-сертификата"));
    }

    // Resolve missing issuers via AIA HTTP URLs and Windows Root/CA Store (up to 3 rounds).
    let http_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(6))
        .build()
        .ok();

    for _round in 0..3 {
        let snapshot = collected.clone();
        let mut added_any = false;

        for (der, _) in &snapshot {
            let parsed = match X509Certificate::from_der(der) {
                Ok((_, c)) => c,
                Err(_) => continue,
            };
            if parsed.subject() == parsed.issuer() {
                continue; // Already self-signed root
            }

            // Check if issuer is already present in `collected`
            let issuer_raw = parsed.issuer().as_raw();
            let already_have_issuer = collected.iter().any(|(d, _)| {
                X509Certificate::from_der(d)
                    .map(|(_, c)| c.subject().as_raw() == issuer_raw)
                    .unwrap_or(false)
            });
            if already_have_issuer {
                continue;
            }

            // 1. Try Windows Root/CA Certificate Store
            for win_der in find_issuer_in_windows_store(issuer_raw) {
                let fp = sha256_hex(&win_der);
                if seen_fps.insert(fp) {
                    collected.push((win_der, "Windows Certificate Store".to_string()));
                    added_any = true;
                }
            }

            // 2. Try AIA caIssuers URLs
            if let Some(client) = &http_client {
                for aia_url in extract_aia_ca_issuers(der) {
                    if let Ok(resp) = client.get(&aia_url).send().await {
                        if resp.status().is_success() {
                            if let Ok(bytes) = resp.bytes().await {
                                let candidates: Vec<Vec<u8>> = if bytes.starts_with(b"-----BEGIN") {
                                    parse_pem_certs(&String::from_utf8_lossy(&bytes))
                                } else {
                                    vec![bytes.to_vec()]
                                };
                                for cand in candidates {
                                    if X509Certificate::from_der(&cand).is_ok() {
                                        let fp = sha256_hex(&cand);
                                        if seen_fps.insert(fp) {
                                            collected.push((cand, format!("AIA ({})", aia_url)));
                                            added_any = true;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        if !added_any {
            break;
        }
    }

    let mut display_infos = Vec::new();
    let mut ca_pem_bundle = String::new();
    let mut root_ca_found = false;

    for (der, source) in &collected {
        if let Ok(info) = inspect_cert_der(der, source) {
            if info.is_ca && info.is_self_signed {
                root_ca_found = true;
            }
            if info.is_ca {
                ca_pem_bundle.push_str(&der_to_pem("CERTIFICATE", der));
            }
            display_infos.push(info);
        }
    }

    if ca_pem_bundle.is_empty() {
        // Fallback: write all collected certificates if none had CA basic constraint
        for (der, _) in &collected {
            ca_pem_bundle.push_str(&der_to_pem("CERTIFICATE", der));
        }
        warnings.push(
            "Среди скачанных сертификатов не найден CA-сертификат. Сохранена серверная цепочка; при ошибке OpenConnect укажите --cafile вручную (План Б)."
                .to_string(),
        );
    } else if !root_ca_found {
        warnings.push(
            "Корневой (self-signed) CA не найден автоматически. Сохранены промежуточные CA; при использовании --no-system-trust может потребоваться указать корневой CA вручную (например, corp-root-ca.pem)."
                .to_string(),
        );
    }

    let certs_dir = storage::profile_certs_dir(root, profile_id);
    fs::create_dir_all(&certs_dir)?;
    let ca_file = certs_dir.join("server-ca.pem");
    fs::write(&ca_file, &ca_pem_bundle)
        .with_context(|| format!("writing {}", ca_file.display()))?;

    Ok(FetchedCertChain {
        final_url: current_url,
        redirect_chain,
        saved_ca_path: "certs/server-ca.pem".to_string(),
        root_ca_found,
        leaf_pin_sha256: first_leaf_pin,
        certs: display_infos,
        warnings,
    })
}

/// Validates certificate configuration of a profile for the main screen status indicator.
pub fn validate_profile_certs(root: &Path, profile: &Profile) -> CertValidationSummary {
    let mut warnings = Vec::new();
    let mut details = Vec::new();
    let mut hard_error = false;

    // 1. Validate client certificate
    match profile.client_cert_mode {
        ClientCertMode::None => {
            details.push("Клиентский сертификат не используется".to_string());
        }
        ClientCertMode::Pfx => {
            match storage::resolve_profile_file(root, &profile.id, &profile.pfx_path) {
                Some(p) if p.exists() => {
                    details.push(format!("PFX: {}", p.file_name().unwrap_or_default().to_string_lossy()));
                }
                Some(p) => {
                    hard_error = true;
                    warnings.push(format!("Файл PFX не найден: {}", p.display()));
                }
                None => {
                    hard_error = true;
                    warnings.push("Не указан файл клиентского PFX-сертификата".to_string());
                }
            }
        }
        ClientCertMode::Pem => {
            match storage::resolve_profile_file(root, &profile.id, &profile.pem_cert_path) {
                Some(p) if p.exists() => {
                    if let Ok(text) = fs::read_to_string(&p) {
                        let ders = parse_pem_certs(&text);
                        if ders.is_empty() {
                            hard_error = true;
                            warnings.push(format!("В файле {} не найдено PEM-сертификатов", p.display()));
                        } else {
                            details.push(format!(
                                "PEM cert: {} ({} серт.)",
                                p.file_name().unwrap_or_default().to_string_lossy(),
                                ders.len()
                            ));
                            check_cert_expiry(&ders[0], "Клиентский сертификат", &mut warnings);
                        }
                    }
                }
                Some(p) => {
                    hard_error = true;
                    warnings.push(format!("Файл клиентского PEM не найден: {}", p.display()));
                }
                None => {
                    hard_error = true;
                    warnings.push("Не указан файл клиентского PEM-сертификата".to_string());
                }
            }

            if !profile.pem_client_ca_path.trim().is_empty() {
                match storage::resolve_profile_file(root, &profile.id, &profile.pem_client_ca_path) {
                    Some(p) if p.exists() => {
                        details.push(format!(
                            "Клиентская цепочка CA: {}",
                            p.file_name().unwrap_or_default().to_string_lossy()
                        ));
                    }
                    Some(p) => {
                        hard_error = true;
                        warnings.push(format!("Файл клиентской цепочки CA не найден: {}", p.display()));
                    }
                    None => {}
                }
            }

            if !profile.pem_key_path.trim().is_empty() {
                match storage::resolve_profile_file(root, &profile.id, &profile.pem_key_path) {
                    Some(p) if p.exists() => {
                        details.push(format!("Ключ: {}", p.file_name().unwrap_or_default().to_string_lossy()));
                    }
                    Some(p) => {
                        hard_error = true;
                        warnings.push(format!("Файл приватного ключа не найден: {}", p.display()));
                    }
                    None => {}
                }
            }
        }
    }

    // 2. Validate server CA / trust
    if !profile.ca_file_path.trim().is_empty() {
        match storage::resolve_profile_file(root, &profile.id, &profile.ca_file_path) {
            Some(p) if p.exists() => {
                if let Ok(text) = fs::read_to_string(&p) {
                    let ders = parse_pem_certs(&text);
                    if ders.is_empty() {
                        hard_error = true;
                        warnings.push(format!("CA bundle {} не содержит PEM-сертификатов", p.display()));
                    } else {
                        details.push(format!(
                            "CA bundle: {} ({} серт.)",
                            p.file_name().unwrap_or_default().to_string_lossy(),
                            ders.len()
                        ));
                    }
                }
            }
            Some(p) => {
                hard_error = true;
                warnings.push(format!("Файл CA bundle не найден: {}", p.display()));
            }
            None => {}
        }
    } else if profile.no_system_trust && profile.server_cert_pin.trim().is_empty() {
        warnings.push("Включён --no-system-trust, но не задан CA bundle и не задан pin-sha256".to_string());
    }

    let ok = !hard_error && warnings.is_empty();
    let status_text = if hard_error {
        warnings
            .first()
            .cloned()
            .unwrap_or_else(|| "Требуется настройка сертификатов".to_string())
    } else if !warnings.is_empty() {
        warnings[0].clone()
    } else {
        "Сертификаты настроены".to_string()
    };

    CertValidationSummary {
        ok,
        status_text,
        warnings,
        details,
    }
}

fn check_cert_expiry(der: &[u8], label: &str, warnings: &mut Vec<String>) {
    if let Ok((_, cert)) = X509Certificate::from_der(der) {
        let now_ts = chrono::Utc::now().timestamp();
        let not_after = cert.validity().not_after.timestamp();
        if not_after < now_ts {
            warnings.push(format!("{} просрочен!", label));
        } else {
            let days_left = (not_after - now_ts) / 86400;
            if days_left <= 14 {
                warnings.push(format!("{} истекает через {} дн.", label, days_left));
            }
        }
    }
}
