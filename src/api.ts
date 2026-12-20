import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import type {
  ConnectionSnapshot,
  FetchedCertChain,
  GlobalConfig,
  OpenConnectCheckResult,
  Profile,
  ProfileSummary,
  RoutingMode,
  UiSnapshot,
  UpdateCheckResult,
} from "./types";

export const api = {
  getPortableRoot: () => invoke<string>("get_portable_root"),
  getGlobalConfig: () => invoke<GlobalConfig>("get_global_config"),
  saveGlobalConfig: (config: GlobalConfig) =>
    invoke<GlobalConfig>("save_global_config", { config }),
  checkOpenconnectBinary: (pathOverride?: string) =>
    invoke<OpenConnectCheckResult>("check_openconnect_binary", {
      pathOverride: pathOverride ?? null,
    }),
  downloadOpenconnectCli: () =>
    invoke<OpenConnectCheckResult>("download_openconnect_cli"),
  updateOpenconnectCli: () =>
    invoke<OpenConnectCheckResult>("update_openconnect_cli"),

  listProfiles: () => invoke<ProfileSummary[]>("list_profiles"),
  saveProfile: (params: {
    profile: Profile;
    vpnPassword?: string;
    clearVpnPassword?: boolean;
    keyPassword?: string;
    clearKeyPassword?: boolean;
  }) => invoke<ProfileSummary>("save_profile", params),
  updateProfileRoutingQuick: (
    profileId: string,
    routingMode: RoutingMode,
    splitDns: boolean
  ) =>
    invoke<ProfileSummary>("update_profile_routing_quick", {
      profileId,
      routingMode,
      splitDns,
    }),
  deleteProfile: (profileId: string) =>
    invoke<void>("delete_profile", { profileId }),
  setActiveProfile: (profileId: string) =>
    invoke<GlobalConfig>("set_active_profile", { profileId }),

  importCertIntoProfile: (profileId: string, sourcePath: string) =>
    invoke<string>("import_cert_into_profile", { profileId, sourcePath }),
  fetchServerCerts: (profileId: string, serverUrl: string) =>
    invoke<FetchedCertChain>("fetch_server_certs", { profileId, serverUrl }),

  getProfileRoutes: (profileId: string) =>
    invoke<string>("get_profile_routes", { profileId }),
  saveProfileRoutes: (profileId: string, content: string) =>
    invoke<number>("save_profile_routes", { profileId, content }),
  getProfileDnsDomains: (profileId: string) =>
    invoke<string>("get_profile_dns_domains", { profileId }),
  saveProfileDnsDomains: (profileId: string, content: string) =>
    invoke<number>("save_profile_dns_domains", { profileId, content }),

  getConnectionSnapshot: () =>
    invoke<ConnectionSnapshot>("get_connection_snapshot"),
  getUiSnapshot: () => invoke<UiSnapshot>("get_ui_snapshot"),
  clearLogs: () => invoke<number>("clear_logs"),
  uiReady: () => invoke<void>("ui_ready"),
  setUnloadInhibited: (inhibited: boolean) =>
    invoke<void>("set_unload_inhibited", { inhibited }),
  getAppVersion: () => invoke<string>("get_app_version"),
  getCachedUpdate: () => invoke<UpdateCheckResult | null>("get_cached_update"),
  skipUpdate: (target: "app" | "cli", versionId: string) =>
    invoke<UpdateCheckResult | null>("skip_update", { target, versionId }),
  checkForUpdates: () => invoke<UpdateCheckResult>("check_for_updates"),
  openExternalUrl: (url: string) => invoke<void>("open_external_url", { url }),
  connectVpn: (profileId: string) => invoke<void>("connect_vpn", { profileId }),
  disconnectVpn: () => invoke<void>("disconnect_vpn"),
  submitMfa: (promptId: string, response: string, rememberChoice = false) =>
    invoke<void>("submit_mfa", { promptId, response, rememberChoice }),
  sendConsoleInput: (text: string) =>
    invoke<void>("send_console_input", { text }),
  forceCleanupNetwork: () => invoke<string[]>("force_cleanup_network"),

  pickFile: async (title: string, filters: { name: string; extensions: string[] }[]) => {
    const selected = await open({
      title,
      multiple: false,
      directory: false,
      filters,
    });
    if (typeof selected === "string") {
      return selected;
    }
    return null;
  },
};
