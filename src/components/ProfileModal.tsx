import React, { useEffect, useState } from "react";
import {
  Check,
  Download,
  Eye,
  EyeOff,
  FolderOpen,
  KeyRound,
  Loader2,
  ShieldAlert,
  ShieldCheck,
  Trash2,
  X,
} from "lucide-react";
import { api } from "../api";
import type {
  ClientCertMode,
  FetchedCertChain,
  Profile,
  ProfileSecretStatus,
} from "../types";

interface ProfileModalProps {
  initialProfile: Profile;
  initialSecrets: ProfileSecretStatus;
  isNew: boolean;
  onClose: () => void;
  onSaved: (profileId: string) => void;
  onDeleted?: () => void;
}

export const ProfileModal: React.FC<ProfileModalProps> = ({
  initialProfile,
  initialSecrets,
  isNew,
  onClose,
  onSaved,
  onDeleted,
}) => {
  const [tab, setTab] = useState<"general" | "certs" | "advanced">("general");
  const [profile, setProfile] = useState<Profile>(() => ({
    ...initialProfile,
    id:
      initialProfile.id ||
      `p-${Math.random().toString(16).slice(2, 10)}`,
  }));

  const [vpnPassword, setVpnPassword] = useState("");
  const [clearVpnPassword, setClearVpnPassword] = useState(false);
  const [showVpnPass, setShowVpnPass] = useState(false);

  const [keyPassword, setKeyPassword] = useState("");
  const [clearKeyPassword, setClearKeyPassword] = useState(false);
  const [showKeyPass, setShowKeyPass] = useState(false);

  const [copyCertsToProfile, setCopyCertsToProfile] = useState(true);
  const [fetchingCerts, setFetchingCerts] = useState(false);
  const [fetchedChain, setFetchedChain] = useState<FetchedCertChain | null>(null);
  const [routesText, setRoutesText] = useState("");
  const [routesLoaded, setRoutesLoaded] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!isNew && initialProfile.id) {
      api
        .getProfileRoutes(initialProfile.id)
        .then((txt) => {
          setRoutesText(txt);
          setRoutesLoaded(true);
        })
        .catch(() => setRoutesLoaded(true));
    } else {
      setRoutesLoaded(true);
    }
  }, [isNew, initialProfile.id]);

  const update = <K extends keyof Profile>(key: K, val: Profile[K]) => {
    setProfile((prev) => ({ ...prev, [key]: val }));
  };

  const pickCertFile = async (
    title: string,
    extensions: string[],
    targetField: "pfxPath" | "pemCertPath" | "pemClientCaPath" | "pemKeyPath" | "caFilePath"
  ) => {
    try {
      const selected = await api.pickFile(title, [
        { name: title, extensions },
        { name: "Все файлы", extensions: ["*"] },
      ]);
      if (!selected) return;
      if (copyCertsToProfile) {
        const rel = await api.importCertIntoProfile(profile.id, selected);
        update(targetField, rel);
      } else {
        update(targetField, selected);
      }
    } catch (e) {
      setError(String(e));
    }
  };

  const handleFetchCerts = async () => {
    if (!profile.serverUrl.trim() || profile.serverUrl.trim() === "https://") {
      setError("Укажите URL VPN-сервера (например, https://vpn.example.com/)");
      return;
    }
    setError(null);
    setFetchingCerts(true);
    try {
      const chain = await api.fetchServerCerts(profile.id, profile.serverUrl);
      setFetchedChain(chain);
      update("caFilePath", chain.savedCaPath);
      if (chain.rootCaFound) {
        update("noSystemTrust", true);
      }
    } catch (e) {
      setError(`Не удалось получить сертификаты: ${String(e)}`);
    } finally {
      setFetchingCerts(false);
    }
  };

  const handleSave = async () => {
    if (!profile.name.trim()) {
      setError("Укажите название профиля");
      setTab("general");
      return;
    }
    if (!profile.serverUrl.trim() || profile.serverUrl.trim() === "https://") {
      setError("Укажите URL сервера");
      setTab("general");
      return;
    }

    setSaving(true);
    setError(null);
    try {
      const saved = await api.saveProfile({
        profile,
        vpnPassword: vpnPassword || undefined,
        clearVpnPassword,
        keyPassword: keyPassword || undefined,
        clearKeyPassword,
      });
      if (routesLoaded && (routesText.trim().length > 0 || !isNew)) {
        await api.saveProfileRoutes(saved.profile.id, routesText);
      }
      onSaved(saved.profile.id);
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  };

  const handleDelete = async () => {
    if (isNew) return;
    try {
      await api.deleteProfile(profile.id);
      onDeleted?.();
    } catch (e) {
      setError(String(e));
    }
  };

  const certModeOptions: { value: ClientCertMode; label: string }[] = [
    { value: "pfx", label: "PFX / P12 (простой)" },
    { value: "pem", label: "PEM (План Б)" },
    { value: "none", label: "Без клиентского" },
  ];

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal" onClick={(e) => e.stopPropagation()}>
        <div className="modal-header">
          <div className="modal-title">
            {isNew ? "Новый профиль подключения" : `Профиль: ${profile.name}`}
          </div>
          <button className="icon-btn" onClick={onClose} title="Закрыть">
            <X size={16} />
          </button>
        </div>

        <div className="modal-body">
          <div className="tabs">
            <button
              className={`tab-btn ${tab === "general" ? "active" : ""}`}
              onClick={() => setTab("general")}
            >
              Основные
            </button>
            <button
              className={`tab-btn ${tab === "certs" ? "active" : ""}`}
              onClick={() => setTab("certs")}
            >
              Сертификаты
            </button>
            <button
              className={`tab-btn ${tab === "advanced" ? "active" : ""}`}
              onClick={() => setTab("advanced")}
            >
              Сеть и CLI
            </button>
          </div>

          {error && <div className="badge badge-red" style={{ padding: "8px 10px", borderRadius: 7 }}>{error}</div>}

          {tab === "general" && (
            <>
              <div className="field">
                <label className="field-label">Название профиля</label>
                <input
                  className="input"
                  placeholder="Corp VPN — vpn.example.com"
                  value={profile.name}
                  onChange={(e) => update("name", e.target.value)}
                />
              </div>

              <div className="field">
                <label className="field-label">URL сервера (HTTPS)</label>
                <div className="inline-row">
                  <input
                    className="input"
                    placeholder="https://vpn.example.com/"
                    value={profile.serverUrl}
                    onChange={(e) => update("serverUrl", e.target.value)}
                  />
                  <button
                    className="btn"
                    onClick={handleFetchCerts}
                    disabled={fetchingCerts}
                    title="Скачать TLS-цепочку сервера и сохранить CA bundle в профиль"
                  >
                    {fetchingCerts ? (
                      <Loader2 size={14} className="spin" />
                    ) : (
                      <Download size={14} />
                    )}
                    <span>Сертификаты</span>
                  </button>
                </div>
              </div>

              {fetchedChain && (
                <div className="hint-box" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                  <div className="inline-row" style={{ justifyContent: "space-between" }}>
                    <span style={{ color: fetchedChain.rootCaFound ? "#4ade80" : "#fbbf24", fontWeight: 500 }}>
                      {fetchedChain.rootCaFound ? (
                        <><ShieldCheck size={13} style={{ verticalAlign: -2, marginRight: 4 }} />Root CA найден и сохранён ({fetchedChain.savedCaPath})</>
                      ) : (
                        <><ShieldAlert size={13} style={{ verticalAlign: -2, marginRight: 4 }} />Сохранено в {fetchedChain.savedCaPath} (Root CA не найден)</>
                      )}
                    </span>
                    <span className="badge badge-green">{fetchedChain.certs.length} серт.</span>
                  </div>
                  {fetchedChain.redirectChain.length > 1 && (
                    <div style={{ fontSize: 11 }}>
                      Редиректы: {fetchedChain.redirectChain.join(" → ")}
                    </div>
                  )}
                  {fetchedChain.warnings.map((w, i) => (
                    <div key={i} style={{ color: "#fbbf24", fontSize: 11.5 }}>{w}</div>
                  ))}
                </div>
              )}

              <div className="field">
                <label className="field-label">Имя пользователя</label>
                <input
                  className="input"
                  placeholder="ivanov.ii"
                  value={profile.username}
                  onChange={(e) => update("username", e.target.value)}
                />
              </div>

              <div className="field">
                <label className="field-label">
                  <span>Пароль подключения (Windows Credential Manager)</span>
                  {initialSecrets.hasVpnPassword && !clearVpnPassword && (
                    <span className="badge badge-green">
                      <KeyRound size={11} /> Сохранён
                    </span>
                  )}
                </label>
                <div className="inline-row">
                  <input
                    className="input"
                    type={showVpnPass ? "text" : "password"}
                    placeholder={
                      initialSecrets.hasVpnPassword && !clearVpnPassword
                        ? "•••••••• (оставьте пустым, чтобы не менять)"
                        : "Введите пароль"
                    }
                    value={vpnPassword}
                    onChange={(e) => {
                      setVpnPassword(e.target.value);
                      setClearVpnPassword(false);
                    }}
                  />
                  <button
                    className="btn btn-sm"
                    onClick={() => setShowVpnPass((s) => !s)}
                    title="Показать/скрыть"
                  >
                    {showVpnPass ? <EyeOff size={14} /> : <Eye size={14} />}
                  </button>
                  {initialSecrets.hasVpnPassword && !clearVpnPassword && (
                    <button
                      className="btn btn-sm btn-danger"
                      onClick={() => {
                        setClearVpnPassword(true);
                        setVpnPassword("");
                      }}
                      title="Удалить пароль из Windows Credential Manager"
                    >
                      Очистить
                    </button>
                  )}
                </div>
              </div>

              <div className="inline-row" style={{ gap: 10 }}>
                <div className="field" style={{ flex: 1 }}>
                  <label className="field-label">Протокол</label>
                  <select
                    className="input"
                    value={profile.protocol}
                    onChange={(e) => update("protocol", e.target.value)}
                  >
                    <option value="anyconnect">anyconnect (Cisco)</option>
                    <option value="gp">gp (GlobalProtect)</option>
                    <option value="nc">nc (Juniper)</option>
                    <option value="pulse">pulse (Pulse Secure)</option>
                    <option value="fortinet">fortinet</option>
                    <option value="f5">f5</option>
                  </select>
                </div>
                <div className="field" style={{ flex: 1 }}>
                  <label className="field-label">Authgroup (опционально)</label>
                  <input
                    className="input"
                    placeholder="по умолчанию"
                    value={profile.authgroup}
                    onChange={(e) => update("authgroup", e.target.value)}
                  />
                </div>
              </div>

              <div className="field">
                <label className="field-label">
                  <span>Фактор MFA по умолчанию (например, 1 или 2)</span>
                  {profile.preferredMfaChoice && (
                    <span className="badge badge-green">Автовыбор: {profile.preferredMfaChoice}</span>
                  )}
                </label>
                <div className="inline-row">
                  <input
                    className="input"
                    placeholder="Пусто — спрашивать каждый раз"
                    value={profile.preferredMfaChoice}
                    onChange={(e) => update("preferredMfaChoice", e.target.value)}
                  />
                  {profile.preferredMfaChoice && (
                    <button
                      type="button"
                      className="btn btn-sm"
                      onClick={() => update("preferredMfaChoice", "")}
                    >
                      Сбросить
                    </button>
                  )}
                </div>
              </div>
            </>
          )}

          {tab === "certs" && (
            <>
              <div className="inline-row" style={{ justifyContent: "space-between" }}>
                <span className="field-label" style={{ margin: 0 }}>Клиентский сертификат</span>
                <label className="checkbox-item" style={{ fontSize: 12 }}>
                  <span
                    className={`check-box ${copyCertsToProfile ? "checked" : ""}`}
                    onClick={() => setCopyCertsToProfile((v) => !v)}
                  >
                    {copyCertsToProfile && <Check size={12} strokeWidth={3} />}
                  </span>
                  <span onClick={() => setCopyCertsToProfile((v) => !v)}>
                    Копировать файлы в папку профиля (portable)
                  </span>
                </label>
              </div>

              <div className="tabs">
                {certModeOptions.map((opt) => (
                  <button
                    key={opt.value}
                    className={`tab-btn ${profile.clientCertMode === opt.value ? "active" : ""}`}
                    onClick={() => update("clientCertMode", opt.value)}
                  >
                    {opt.label}
                  </button>
                ))}
              </div>

              {profile.clientCertMode === "pfx" && (
                <>
                  <div className="field">
                    <label className="field-label">Файл PFX / P12</label>
                    <div className="inline-row">
                      <input
                        className="input"
                        placeholder="certs/client.pfx"
                        value={profile.pfxPath}
                        onChange={(e) => update("pfxPath", e.target.value)}
                      />
                      <button
                        className="btn"
                        onClick={() => pickCertFile("Выберите PFX/P12", ["pfx", "p12"], "pfxPath")}
                      >
                        <FolderOpen size={14} /> Обзор
                      </button>
                    </div>
                  </div>

                  <div className="field">
                    <label className="field-label">
                      <span>Пароль PFX (Windows Credential Manager)</span>
                      {initialSecrets.hasKeyPassword && !clearKeyPassword && (
                        <span className="badge badge-green">
                          <KeyRound size={11} /> Сохранён
                        </span>
                      )}
                    </label>
                    <div className="inline-row">
                      <input
                        className="input"
                        type={showKeyPass ? "text" : "password"}
                        placeholder={
                          initialSecrets.hasKeyPassword && !clearKeyPassword
                            ? "•••••••• (оставьте пустым, чтобы не менять)"
                            : "Пароль от PFX (если есть)"
                        }
                        value={keyPassword}
                        onChange={(e) => {
                          setKeyPassword(e.target.value);
                          setClearKeyPassword(false);
                        }}
                      />
                      <button
                        className="btn btn-sm"
                        onClick={() => setShowKeyPass((s) => !s)}
                      >
                        {showKeyPass ? <EyeOff size={14} /> : <Eye size={14} />}
                      </button>
                      {initialSecrets.hasKeyPassword && !clearKeyPassword && (
                        <button
                          className="btn btn-sm btn-danger"
                          onClick={() => {
                            setClearKeyPassword(true);
                            setKeyPassword("");
                          }}
                        >
                          Очистить
                        </button>
                      )}
                    </div>
                  </div>

                  <label className="checkbox-item" style={{ fontSize: 12.5 }}>
                    <span
                      className={`check-box ${profile.pfxExtractToTempPem ? "checked" : ""}`}
                      onClick={() =>
                        update("pfxExtractToTempPem", !profile.pfxExtractToTempPem)
                      }
                    >
                      {profile.pfxExtractToTempPem && <Check size={12} strokeWidth={3} />}
                    </span>
                    <span
                      onClick={() =>
                        update("pfxExtractToTempPem", !profile.pfxExtractToTempPem)
                      }
                    >
                      Авто-извлечение PFX в защищённые временные PEM (обход ограничений GnuTLS)
                    </span>
                  </label>
                </>
              )}

              {profile.clientCertMode === "pem" && (
                <>
                  <div className="field">
                    <label className="field-label">Клиентский сертификат (--certificate, PEM / fullchain)</label>
                    <div className="inline-row">
                      <input
                        className="input"
                        placeholder="certs/client-fullchain.pem"
                        value={profile.pemCertPath}
                        onChange={(e) => update("pemCertPath", e.target.value)}
                      />
                      <button
                        className="btn"
                        onClick={() =>
                          pickCertFile("Клиентский сертификат PEM", ["pem", "crt", "cer"], "pemCertPath")
                        }
                      >
                        <FolderOpen size={14} />
                      </button>
                    </div>
                  </div>

                  <div className="field">
                    <label className="field-label">Клиентская цепочка CA (опционально, склеится с cert)</label>
                    <div className="inline-row">
                      <input
                        className="input"
                        placeholder="certs/client-ca-chain.pem"
                        value={profile.pemClientCaPath}
                        onChange={(e) => update("pemClientCaPath", e.target.value)}
                      />
                      <button
                        className="btn"
                        onClick={() =>
                          pickCertFile("Клиентская цепочка CA", ["pem", "crt"], "pemClientCaPath")
                        }
                      >
                        <FolderOpen size={14} />
                      </button>
                    </div>
                  </div>

                  <div className="field">
                    <label className="field-label">Приватный ключ (--sslkey, PEM)</label>
                    <div className="inline-row">
                      <input
                        className="input"
                        placeholder="certs/client.key"
                        value={profile.pemKeyPath}
                        onChange={(e) => update("pemKeyPath", e.target.value)}
                      />
                      <button
                        className="btn"
                        onClick={() =>
                          pickCertFile("Приватный ключ PEM", ["key", "pem"], "pemKeyPath")
                        }
                      >
                        <FolderOpen size={14} />
                      </button>
                    </div>
                  </div>

                  <div className="field">
                    <label className="field-label">
                      <span>Пароль от ключа PEM (если зашифрован, CredMan)</span>
                      {initialSecrets.hasKeyPassword && !clearKeyPassword && (
                        <span className="badge badge-green">Сохранён</span>
                      )}
                    </label>
                    <input
                      className="input"
                      type="password"
                      placeholder="Оставьте пустым, если ключ без пароля"
                      value={keyPassword}
                      onChange={(e) => {
                        setKeyPassword(e.target.value);
                        setClearKeyPassword(false);
                      }}
                    />
                  </div>
                </>
              )}

              <div style={{ borderTop: "1px solid var(--border)", paddingTop: 12, display: "flex", flexDirection: "column", gap: 10 }}>
                <div className="inline-row" style={{ justifyContent: "space-between" }}>
                  <span className="field-label" style={{ margin: 0 }}>Серверные CA (доверие TLS)</span>
                  <button
                    className="btn btn-sm"
                    onClick={handleFetchCerts}
                    disabled={fetchingCerts}
                  >
                    {fetchingCerts ? <Loader2 size={12} className="spin" /> : <Download size={12} />}
                    Получить с сервера
                  </button>
                </div>

                <div className="field">
                  <label className="field-label">Серверный CA bundle (--cafile, например corp-root-ca.pem)</label>
                  <div className="inline-row">
                    <input
                      className="input"
                      placeholder="certs/server-ca.pem"
                      value={profile.caFilePath}
                      onChange={(e) => update("caFilePath", e.target.value)}
                    />
                    <button
                      className="btn"
                      onClick={() =>
                        pickCertFile("Серверный CA bundle PEM", ["pem", "crt", "cer"], "caFilePath")
                      }
                    >
                      <FolderOpen size={14} />
                    </button>
                  </div>
                </div>

                <label className="checkbox-item" style={{ fontSize: 13 }}>
                  <span
                    className={`check-box ${profile.noSystemTrust ? "checked" : ""}`}
                    onClick={() => update("noSystemTrust", !profile.noSystemTrust)}
                  >
                    {profile.noSystemTrust && <Check size={12} strokeWidth={3} />}
                  </span>
                  <span onClick={() => update("noSystemTrust", !profile.noSystemTrust)}>
                    Использовать только указанный CA bundle (--no-system-trust)
                  </span>
                </label>

                <div className="field">
                  <label className="field-label">Закрепление сертификата (--servercert, опционально)</label>
                  <input
                    className="input"
                    placeholder="pin-sha256:..."
                    value={profile.serverCertPin}
                    onChange={(e) => update("serverCertPin", e.target.value)}
                  />
                </div>

                {fetchedChain && fetchedChain.certs.length > 0 && (
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    <span className="field-label">Полученная цепочка:</span>
                    {fetchedChain.certs.map((c, idx) => (
                      <div key={idx} className="cert-chain-item">
                        <div className="inline-row" style={{ justifyContent: "space-between" }}>
                          <strong style={{ color: "#e4e4e7" }}>{c.subject}</strong>
                          <span className={`badge ${c.isSelfSigned ? "badge-green" : c.isCa ? "badge-amber" : ""}`}>
                            {c.isSelfSigned ? "Root CA" : c.isCa ? "Intermediate CA" : "Leaf"}
                          </span>
                        </div>
                        <div style={{ color: "var(--text-muted)" }}>Issuer: {c.issuer}</div>
                        <div style={{ color: "var(--text-dim)" }}>
                          До: {c.notAfter} · Источник: {c.source}
                        </div>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            </>
          )}

          {tab === "advanced" && (
            <>
              <label className="checkbox-item" style={{ fontSize: 13.5 }}>
                <span
                  className={`check-box ${
                    profile.routingMode === "server" ? "checked" : ""
                  }`}
                  onClick={() =>
                    update(
                      "routingMode",
                      profile.routingMode === "server" ? "allowedOnly" : "server"
                    )
                  }
                >
                  {profile.routingMode === "server" && (
                    <Check size={12} strokeWidth={3} />
                  )}
                </span>
                <span
                  onClick={() =>
                    update(
                      "routingMode",
                      profile.routingMode === "server" ? "allowedOnly" : "server"
                    )
                  }
                >
                  Получать маршруты с сервера
                </span>
              </label>

              {profile.routingMode === "server" ? (
                <div className="hint-box">
                  При подключении будут автоматически применены маршруты, переданные
                  VPN-сервером (CISCO_SPLIT_INC или туннель по умолчанию). Снимите
                  галочку выше, чтобы вручную задать список разрешённых сетей в routes.txt.
                </div>
              ) : (
                <div className="hint-box" style={{ fontFamily: "Cascadia Code, Consolas, monospace", fontSize: 11.5 }}>
                  <div style={{ fontFamily: "inherit", color: "var(--text)", marginBottom: 4 }}>
                    Примеры маршрутов (по одному IPv4 CIDR на строку, # — комментарий):
                  </div>
                  <div>10.0.0.0/8</div>
                  <div>172.16.0.0/12</div>
                  <div>192.168.100.10/32 # отдельный хост</div>
                </div>
              )}

              <div className="field">
                <label className="field-label">
                  <span>Разрешённые сети (routes.txt)</span>
                  {profile.routingMode === "server" && (
                    <span style={{ color: "var(--text-dim)" }}>
                      отключено — маршруты берутся с сервера
                    </span>
                  )}
                </label>
                <textarea
                  className="textarea"
                  style={{ minHeight: 130 }}
                  disabled={profile.routingMode === "server"}
                  placeholder={"10.0.0.0/8\n172.16.0.0/12\n192.168.100.10/32"}
                  value={routesText}
                  onChange={(e) => setRoutesText(e.target.value)}
                  spellCheck={false}
                />
              </div>

              {profile.routingMode === "allowedOnly" && (
                <label className="checkbox-item" style={{ fontSize: 12.5 }}>
                  <span
                    className={`check-box ${profile.enforceServerPolicy ? "checked" : ""}`}
                    onClick={() =>
                      update("enforceServerPolicy", !profile.enforceServerPolicy)
                    }
                  >
                    {profile.enforceServerPolicy && <Check size={12} strokeWidth={3} />}
                  </span>
                  <span
                    onClick={() =>
                      update("enforceServerPolicy", !profile.enforceServerPolicy)
                    }
                  >
                    Не выходить за рамки корпоративной политики сервера (CISCO_SPLIT_INC)
                  </span>
                </label>
              )}

              <div className="field">
                <label className="field-label">Дополнительные аргументы OpenConnect CLI</label>
                <input
                  className="input"
                  placeholder='--useragent="AnyConnect Windows 4.10" --reconnect-timeout=30'
                  value={profile.extraArgs}
                  onChange={(e) => update("extraArgs", e.target.value)}
                />
              </div>
            </>
          )}
        </div>

        <div className="modal-footer">
          <div>
            {!isNew && (
              <button className="btn btn-danger" onClick={handleDelete}>
                <Trash2 size={14} /> Удалить
              </button>
            )}
          </div>
          <div className="inline-row">
            <button className="btn" onClick={onClose}>
              Отмена
            </button>
            <button
              className="btn btn-primary"
              onClick={handleSave}
              disabled={saving}
            >
              {saving ? <Loader2 size={14} className="spin" /> : null}
              Сохранить
            </button>
          </div>
        </div>
      </div>
    </div>
  );
};
