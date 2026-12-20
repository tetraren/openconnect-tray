export type RoutingMode = "server" | "allowedOnly";
export type ClientCertMode = "none" | "pfx" | "pem";
export type ConnectionStatus =
  | "disconnected"
  | "connecting"
  | "waitingMfa"
  | "connected"
  | "disconnecting"
  | "error";

export interface GlobalConfig {
  openconnectPath: string;
  activeProfileId: string | null;
  minimizeToTrayOnClose: boolean;
  autoConnectOnStart: boolean;
  verboseLogging: boolean;
  checkUpdates: boolean;
  skippedAppVersion?: string | null;
  skippedCliVersion?: string | null;
}

export interface Profile {
  id: string;
  name: string;
  serverUrl: string;
  protocol: string;
  authgroup: string;
  username: string;
  clientCertMode: ClientCertMode;
  pfxPath: string;
  pfxExtractToTempPem: boolean;
  pemCertPath: string;
  pemClientCaPath: string;
  pemKeyPath: string;
  caFilePath: string;
  noSystemTrust: boolean;
  serverCertPin: string;
  routingMode: RoutingMode;
  enforceServerPolicy: boolean;
  splitDns: boolean;
  preferredMfaChoice: string;
  extraArgs: string;
}

export interface ProfileSecretStatus {
  hasVpnPassword: boolean;
  hasKeyPassword: boolean;
}

export interface CertValidationSummary {
  ok: boolean;
  statusText: string;
  warnings: string[];
  details: string[];
}

export interface ProfileSummary {
  profile: Profile;
  secrets: ProfileSecretStatus;
  certStatus: CertValidationSummary;
  routesCount: number;
  dnsDomainsCount: number;
}

export interface CertDisplayInfo {
  subject: string;
  issuer: string;
  notBefore: string;
  notAfter: string;
  isCa: boolean;
  isSelfSigned: boolean;
  sha256Fingerprint: string;
  source: string;
}

export interface FetchedCertChain {
  finalUrl: string;
  redirectChain: string[];
  savedCaPath: string;
  rootCaFound: boolean;
  leafPinSha256: string;
  certs: CertDisplayInfo[];
  warnings: string[];
}

export interface ConnectionSnapshot {
  status: ConnectionStatus;
  profileId: string | null;
  vpnIp: string | null;
  connectedAtMs: number | null;
  lastError: string | null;
  commandPreview: string | null;
  statusDetail: string | null;
  awaitingConfirmation: boolean;
  attemptId: number;
}

export interface MfaChoice {
  value: string;
  label: string;
}

export interface MfaPromptEvent {
  promptId: string;
  promptLabel: string;
  contextLines: string[];
  choices: MfaChoice[];
  isSecret: boolean;
  allowEmptyEnter: boolean;
}

export interface LogEvent {
  seq: number;
  timestamp: string;
  level: "info" | "warn" | "error" | "success" | string;
  message: string;
}

export interface UiSnapshot {
  lastLogSeq: number;
  connection: ConnectionSnapshot;
  pendingPrompt: MfaPromptEvent | null;
  logs: LogEvent[];
}

export interface OpenConnectCheckResult {
  resolvedPath: string;
  exists: boolean;
  versionLine: string | null;
  error: string | null;
}

export interface AppUpdateInfo {
  currentVersion: string;
  latestVersion: string | null;
  updateAvailable: boolean;
  skipped: boolean;
  releaseUrl: string;
  releaseName: string | null;
  error: string | null;
}

export interface CliUpdateInfo {
  installed: boolean;
  currentVersion: string | null;
  latestId: string | null;
  latestLabel: string | null;
  updateAvailable: boolean;
  skipped: boolean;
  error: string | null;
}

export interface UpdateCheckResult {
  app: AppUpdateInfo;
  cli: CliUpdateInfo;
  checkedAtMs: number;
}

export interface CliDownloadProgress {
  stage: string;
  downloadedBytes: number;
  totalBytes: number | null;
  percent: number | null;
  message: string;
}

export function createEmptyProfile(): Profile {
  return {
    id: "",
    name: "",
    serverUrl: "https://",
    protocol: "anyconnect",
    authgroup: "",
    username: "",
    clientCertMode: "pfx",
    pfxPath: "",
    pfxExtractToTempPem: true,
    pemCertPath: "",
    pemClientCaPath: "",
    pemKeyPath: "",
    caFilePath: "",
    noSystemTrust: true,
    serverCertPin: "",
    routingMode: "allowedOnly",
    enforceServerPolicy: true,
    splitDns: true,
    preferredMfaChoice: "",
    extraArgs: "",
  };
}
