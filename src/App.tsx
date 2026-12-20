import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  ArrowDown,
  Check,
  CheckCircle2,
  ChevronDown,
  Download,
  ExternalLink,
  Loader2,
  Pencil,
  Plus,
  Settings,
  Shield,
  Terminal,
  X,
} from "lucide-react";
import { api } from "./api";
import { ActionWaitModal } from "./components/ActionWaitModal";
import { ConsoleDrawer } from "./components/ConsoleDrawer";
import { DownloadCliModal } from "./components/DownloadCliModal";
import { MfaModal } from "./components/MfaModal";
import { ProfileModal } from "./components/ProfileModal";
import { RoutesEditorModal } from "./components/RoutesEditorModal";
import { SettingsModal } from "./components/SettingsModal";
import {
  createEmptyProfile,
  type CliDownloadProgress,
  type ConnectionSnapshot,
  type GlobalConfig,
  type LogEvent,
  type MfaPromptEvent,
  type ProfileSummary,
  type RoutingMode,
  type UpdateCheckResult,
} from "./types";

function formatDuration(sinceMs: number | null, nowMs: number): string {
  if (!sinceMs) return "";
  const totalSec = Math.max(0, Math.floor((nowMs - sinceMs) / 1000));
  const h = Math.floor(totalSec / 3600);
  const m = Math.floor((totalSec % 3600) / 60);
  const s = totalSec % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${pad(h)}:${pad(m)}:${pad(s)}` : `${pad(m)}:${pad(s)}`;
}

export default function App() {
  const [config, setConfig] = useState<GlobalConfig>({
    openconnectPath: "",
    activeProfileId: null,
    minimizeToTrayOnClose: true,
    autoConnectOnStart: false,
    verboseLogging: false,
    checkUpdates: true,
  });
  const [profiles, setProfiles] = useState<ProfileSummary[]>([]);
  const [selectedProfileId, setSelectedProfileId] = useState<string>("");
  const [snapshot, setSnapshot] = useState<ConnectionSnapshot>({
    status: "disconnected",
    profileId: null,
    vpnIp: null,
    connectedAtMs: null,
    lastError: null,
    commandPreview: null,
    statusDetail: null,
    awaitingConfirmation: false,
    attemptId: 0,
  });
  const [logs, setLogs] = useState<LogEvent[]>([]);
  const [mfaPrompt, setMfaPrompt] = useState<MfaPromptEvent | null>(null);
  const [mfaSubmitting, setMfaSubmitting] = useState(false);
  const [waitModalDismissed, setWaitModalDismissed] = useState(false);

  const [showConsole, setShowConsole] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [missingCliPath, setMissingCliPath] = useState<string | null>(null);
  const [updateInfo, setUpdateInfo] = useState<UpdateCheckResult | null>(null);
  const [updatingCli, setUpdatingCli] = useState(false);
  const [cliUpdateProgress, setCliUpdateProgress] = useState<CliDownloadProgress | null>(null);
  const [cliUpdateError, setCliUpdateError] = useState<string | null>(null);
  const [profileModal, setProfileModal] = useState<{
    open: boolean;
    isNew: boolean;
    summary?: ProfileSummary;
  }>({ open: false, isNew: false });
  const [routesModal, setRoutesModal] = useState<{
    open: boolean;
    tab: "routes" | "dns";
  }>({ open: false, tab: "routes" });

  const [nowMs, setNowMs] = useState(Date.now());
  const [isAtBottom, setIsAtBottom] = useState(true);
  const logBoxRef = useRef<HTMLDivElement>(null);
  const lastLogSeqRef = useRef<number>(0);

  const refreshData = useCallback(async (preferProfileId?: string) => {
    try {
      const [cfg, list, snap] = await Promise.all([
        api.getGlobalConfig(),
        api.listProfiles(),
        api.getConnectionSnapshot(),
      ]);
      setConfig(cfg);
      setProfiles(list);
      setSnapshot(snap);

      const candidate =
        preferProfileId ||
        cfg.activeProfileId ||
        list[0]?.profile.id ||
        "";
      if (candidate && list.some((p) => p.profile.id === candidate)) {
        setSelectedProfileId(candidate);
      } else if (list.length > 0) {
        setSelectedProfileId(list[0].profile.id);
      } else {
        setSelectedProfileId("");
      }
    } catch (e) {
      setLogs((prev) => [
        ...prev,
        {
          seq: 0,
          timestamp: new Date().toLocaleTimeString(),
          level: "error",
          message: `Ошибка загрузки конфигурации: ${String(e)}`,
        },
      ]);
    }
  }, []);

  useEffect(() => {
    let cancelled = false;
    let hydrating = true;

    const bufferedLogs: LogEvent[] = [];
    let bufferedClearedSeq: number | null = null;
    let bufferedStatus: ConnectionSnapshot | null = null;
    let bufferedMfaSet = false;
    let bufferedMfa: MfaPromptEvent | null = null;
    const unlisteners: Array<() => void> = [];

    const init = async () => {
      try {
        // 1. Register all event listeners BEFORE requesting authoritative snapshot
        const [
          unLog,
          unLogsCleared,
          unStatus,
          unMfa,
          unMfaClear,
          unProfilesUpdated,
          unUpdateAvailable,
        ] = await Promise.all([
          listen<LogEvent>("vpn-log", (ev) => {
            if (hydrating) {
              bufferedLogs.push(ev.payload);
              return;
            }
            if (ev.payload.seq > 0 && ev.payload.seq <= lastLogSeqRef.current) {
              return;
            }
            if (ev.payload.seq > lastLogSeqRef.current) {
              lastLogSeqRef.current = ev.payload.seq;
            }
            setLogs((prev) => {
              const next = prev.length >= 600 ? prev.slice(prev.length - 599) : prev;
              return [...next, ev.payload];
            });
          }),
          listen<number>("vpn-logs-cleared", (ev) => {
            if (hydrating) {
              bufferedClearedSeq =
                bufferedClearedSeq === null
                  ? ev.payload
                  : Math.max(bufferedClearedSeq, ev.payload);
              return;
            }
            if (ev.payload > lastLogSeqRef.current) {
              lastLogSeqRef.current = ev.payload;
            }
            setLogs([]);
          }),
          listen<ConnectionSnapshot>("vpn-status", (ev) => {
            if (hydrating) {
              bufferedStatus = ev.payload;
              return;
            }
            setSnapshot(ev.payload);
          }),
          listen<MfaPromptEvent>("mfa-prompt", (ev) => {
            if (hydrating) {
              bufferedMfaSet = true;
              bufferedMfa = ev.payload;
              return;
            }
            setMfaPrompt(ev.payload);
          }),
          listen("mfa-clear", () => {
            if (hydrating) {
              bufferedMfaSet = true;
              bufferedMfa = null;
              return;
            }
            setMfaPrompt(null);
          }),
          listen<string>("profiles-updated", (ev) => {
            refreshData(ev.payload);
          }),
          listen<UpdateCheckResult>("update-available", (ev) => {
            setUpdateInfo(ev.payload);
          }),
        ]);

        if (cancelled) {
          unLog();
          unLogsCleared();
          unStatus();
          unMfa();
          unMfaClear();
          unProfilesUpdated();
          unUpdateAvailable();
          return;
        }
        unlisteners.push(
          unLog,
          unLogsCleared,
          unStatus,
          unMfa,
          unMfaClear,
          unProfilesUpdated,
          unUpdateAvailable
        );

        // 2. Pull authoritative state from Rust (config, profiles, snapshot, MFA, logs, update)
        const [cfg, list, uiSnap, cachedUpdate] = await Promise.all([
          api.getGlobalConfig(),
          api.listProfiles(),
          api.getUiSnapshot(),
          api.getCachedUpdate().catch(() => null),
        ]);
        if (cancelled) return;

        setConfig(cfg);
        setProfiles(list);
        if (cachedUpdate) {
          setUpdateInfo(cachedUpdate);
        }

        const candidate =
          cfg.activeProfileId || list[0]?.profile.id || "";
        if (candidate && list.some((p) => p.profile.id === candidate)) {
          setSelectedProfileId(candidate);
        } else if (list.length > 0) {
          setSelectedProfileId(list[0].profile.id);
        } else {
          setSelectedProfileId("");
        }

        // 3. Reconcile snapshot + any events buffered during hydration
        const wasClearedNewer =
          bufferedClearedSeq !== null && bufferedClearedSeq >= uiSnap.lastLogSeq;
        let maxSeq = wasClearedNewer
          ? bufferedClearedSeq!
          : uiSnap.lastLogSeq;
        const mergedLogs: LogEvent[] = wasClearedNewer ? [] : [...uiSnap.logs];

        for (const item of bufferedLogs) {
          if (item.seq === 0 || item.seq > maxSeq) {
            if (item.seq > maxSeq) {
              maxSeq = item.seq;
            }
            mergedLogs.push(item);
          }
        }
        lastLogSeqRef.current = maxSeq;
        setLogs(
          mergedLogs.length > 600
            ? mergedLogs.slice(mergedLogs.length - 600)
            : mergedLogs
        );
        setSnapshot(bufferedStatus ?? uiSnap.connection);
        setMfaPrompt(bufferedMfaSet ? bufferedMfa : uiSnap.pendingPrompt);
      } catch (e) {
        if (!cancelled) {
          setLogs((prev) => [
            ...prev,
            {
              seq: 0,
              timestamp: new Date().toLocaleTimeString(),
              level: "error",
              message: `Ошибка инициализации интерфейса: ${String(e)}`,
            },
          ]);
        }
      } finally {
        hydrating = false;
        if (!cancelled) {
          // 4. Signal Rust WindowManager that React is hydrated and ready to be shown
          api.uiReady().catch(() => {});

          // Non-blocking check whether openconnect.exe is present; offer to download into cli\ if missing
          api
            .checkOpenconnectBinary()
            .then((res) => {
              if (!cancelled && !res.exists) {
                setMissingCliPath(res.resolvedPath);
              }
            })
            .catch(() => {});
        }
      }
    };

    init();

    return () => {
      cancelled = true;
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  }, [refreshData]);

  // Prevent delayed WebView2 unload while an editor modal or CLI update is active
  const unloadInhibited =
    profileModal.open || routesModal.open || showSettings || updatingCli;

  useEffect(() => {
    api.setUnloadInhibited(unloadInhibited).catch(() => {});
  }, [unloadInhibited]);

  useEffect(() => {
    if (!updatingCli) return;
    const unlisten = listen<CliDownloadProgress>("cli-download-progress", (ev) => {
      setCliUpdateProgress(ev.payload);
    });
    return () => {
      unlisten.then((f) => f());
    };
  }, [updatingCli]);

  useEffect(() => {
    if (!snapshot.awaitingConfirmation) {
      setWaitModalDismissed(false);
    }
  }, [snapshot.awaitingConfirmation, snapshot.attemptId]);

  useEffect(() => {
    if (snapshot.status !== "connected") return;
    const id = setInterval(() => setNowMs(Date.now()), 1000);
    return () => clearInterval(id);
  }, [snapshot.status]);

  useEffect(() => {
    if (isAtBottom && logBoxRef.current) {
      logBoxRef.current.scrollTop = logBoxRef.current.scrollHeight;
    }
  }, [logs, isAtBottom]);

  const activeSummary = useMemo(
    () => profiles.find((p) => p.profile.id === selectedProfileId) || null,
    [profiles, selectedProfileId]
  );

  const connectingProfileName = useMemo(() => {
    if (snapshot.profileId) {
      const found = profiles.find((p) => p.profile.id === snapshot.profileId);
      if (found) return found.profile.name;
    }
    return activeSummary?.profile.name ?? null;
  }, [profiles, snapshot.profileId, activeSummary]);

  const isBusy =
    snapshot.status === "connecting" ||
    snapshot.status === "waitingMfa" ||
    snapshot.status === "connected" ||
    snapshot.status === "disconnecting";

  const handleSelectProfile = async (id: string) => {
    setSelectedProfileId(id);
    try {
      const updated = await api.setActiveProfile(id);
      setConfig(updated);
    } catch {
      // ignore
    }
  };

  const handleToggleVerbose = async () => {
    if (isBusy) return;
    const nextCfg = { ...config, verboseLogging: !config.verboseLogging };
    setConfig(nextCfg);
    try {
      const saved = await api.saveGlobalConfig(nextCfg);
      setConfig(saved);
    } catch {
      // ignore
    }
  };

  const handleQuickRoutingChange = async (
    routingMode: RoutingMode,
    splitDns: boolean
  ) => {
    if (!activeSummary || isBusy) return;
    try {
      const updated = await api.updateProfileRoutingQuick(
        activeSummary.profile.id,
        routingMode,
        splitDns
      );
      setProfiles((prev) =>
        prev.map((p) =>
          p.profile.id === updated.profile.id ? updated : p
        )
      );
    } catch (e) {
      setLogs((prev) => [
        ...prev,
        {
          seq: 0,
          timestamp: new Date().toLocaleTimeString(),
          level: "error",
          message: `Ошибка сохранения маршрутизации: ${String(e)}`,
        },
      ]);
    }
  };

  const handleConnectToggle = async () => {
    if (
      snapshot.status === "connected" ||
      snapshot.status === "connecting" ||
      snapshot.status === "waitingMfa"
    ) {
      try {
        await api.disconnectVpn();
      } catch (e) {
        setLogs((prev) => [
          ...prev,
          {
            seq: 0,
            timestamp: new Date().toLocaleTimeString(),
            level: "error",
            message: `Ошибка отключения: ${String(e)}`,
          },
        ]);
      }
      return;
    }

    if (!activeSummary) {
      setProfileModal({ open: true, isNew: true });
      return;
    }

    try {
      await api.connectVpn(activeSummary.profile.id);
    } catch (e) {
      setLogs((prev) => [
        ...prev,
        {
          seq: 0,
          timestamp: new Date().toLocaleTimeString(),
          level: "error",
          message: String(e),
        },
      ]);
    }
  };

  const handleSubmitMfa = async (response: string, rememberChoice: boolean) => {
    if (!mfaPrompt || mfaSubmitting) return;
    const pid = mfaPrompt.promptId;
    setMfaSubmitting(true);
    try {
      await api.submitMfa(pid, response, rememberChoice);
      setMfaPrompt(null);
    } catch (e) {
      setLogs((prev) => [
        ...prev,
        {
          seq: 0,
          timestamp: new Date().toLocaleTimeString(),
          level: "error",
          message: `Ошибка отправки MFA: ${String(e)}`,
        },
      ]);
      // Re-sync with authoritative Rust state so stale or active prompts remain accurate
      api
        .getUiSnapshot()
        .then((ui) => {
          setSnapshot(ui.connection);
          setMfaPrompt(ui.pendingPrompt);
        })
        .catch(() => {});
    } finally {
      setMfaSubmitting(false);
    }
  };

  const handleCancelMfa = async () => {
    setMfaPrompt(null);
    await api.disconnectVpn().catch(() => {});
  };

  const handleLogScroll = () => {
    const el = logBoxRef.current;
    if (!el) return;
    const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
    setIsAtBottom(atBottom);
  };

  const scrollToBottom = () => {
    if (logBoxRef.current) {
      logBoxRef.current.scrollTop = logBoxRef.current.scrollHeight;
      setIsAtBottom(true);
    }
  };

  const handleUpdateCliFromBanner = async () => {
    if (updatingCli) return;
    setUpdatingCli(true);
    setCliUpdateError(null);
    setCliUpdateProgress({
      stage: "disconnecting",
      downloadedBytes: 0,
      totalBytes: null,
      percent: null,
      message: "Подготовка к обновлению OpenConnect CLI...",
    });
    try {
      await api.updateOpenconnectCli();
      const updated = await api.getCachedUpdate().catch(() => null);
      if (updated) {
        setUpdateInfo(updated);
      }
    } catch (e) {
      setCliUpdateError(String(e));
    } finally {
      setUpdatingCli(false);
    }
  };

  const handleSkipUpdate = async (target: "app" | "cli", versionId: string) => {
    try {
      const updated = await api.skipUpdate(target, versionId);
      if (updated) {
        setUpdateInfo(updated);
      }
    } catch {
      // ignore
    }
  };

  const showAppUpdateBanner = Boolean(
    updateInfo?.app.updateAvailable &&
      !updateInfo.app.skipped &&
      updateInfo.app.latestVersion
  );
  const showCliUpdateBanner = Boolean(
    (updateInfo?.cli.updateAvailable &&
      !updateInfo.cli.skipped &&
      updateInfo.cli.latestId) ||
      updatingCli ||
      cliUpdateError
  );

  const shieldColor =
    snapshot.status === "connected"
      ? "#22c55e"
      : snapshot.status === "connecting" || snapshot.status === "waitingMfa"
      ? "#f59e0b"
      : snapshot.status === "error"
      ? "#ef4444"
      : "#e4e4e7";

  const buttonClass =
    snapshot.status === "connected"
      ? "connect-btn connected"
      : snapshot.status === "connecting" ||
        snapshot.status === "waitingMfa" ||
        snapshot.status === "disconnecting"
      ? "connect-btn connecting"
      : snapshot.status === "error"
      ? "connect-btn error"
      : "connect-btn";

  const buttonLabel = (() => {
    switch (snapshot.status) {
      case "connected": {
        const dur = formatDuration(snapshot.connectedAtMs, nowMs);
        const ip = snapshot.vpnIp ? ` · ${snapshot.vpnIp}` : "";
        return `Отключиться${ip}${dur ? ` · ${dur}` : ""}`;
      }
      case "connecting":
        return snapshot.statusDetail
          ? `${snapshot.statusDetail} (Отмена)`
          : "Подключение... (Отмена)";
      case "waitingMfa":
        return "Ожидание MFA... (Отмена)";
      case "disconnecting":
        return "Отключение...";
      default:
        return activeSummary ? "Подключиться" : "Создать профиль подключения";
    }
  })();

  return (
    <div className="app-shell">
      {/* Header */}
      <header className="app-header">
        <div className="brand">
          <Shield size={20} color={shieldColor} strokeWidth={2} />
          <span className="brand-title">OpenConnect Tray</span>
        </div>
        <div className="header-actions">
          <button
            className="icon-btn"
            onClick={() => setShowSettings(true)}
            title="Настройки OpenConnect CLI и приложения"
          >
            <Settings size={16} />
            <span>Настройки</span>
          </button>
        </div>
      </header>

      {/* Update Available Banner */}
      {(showAppUpdateBanner || showCliUpdateBanner) && (
        <div className="update-banner">
          {showAppUpdateBanner && updateInfo?.app.latestVersion && (
            <div className="update-banner-row">
              <div className="update-banner-main">
                <Download size={15} color="#4ade80" style={{ flexShrink: 0 }} />
                <span>
                  OpenConnect Tray <strong>v{updateInfo.app.latestVersion}</strong>
                </span>
              </div>
              <div className="update-banner-actions">
                <button
                  className="btn btn-sm btn-primary"
                  onClick={() => api.openExternalUrl(updateInfo.app.releaseUrl).catch(() => {})}
                >
                  <ExternalLink size={12} /> Скачать
                </button>
                <button
                  className="btn btn-sm"
                  onClick={() => handleSkipUpdate("app", updateInfo.app.latestVersion!)}
                  title="Не предлагать обновление на эту версию при запуске"
                >
                  Не обновлять
                </button>
              </div>
            </div>
          )}

          {showCliUpdateBanner && (
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <div className="update-banner-row">
                <div className="update-banner-main">
                  <Download size={15} color="#4ade80" style={{ flexShrink: 0 }} />
                  <span>
                    OpenConnect CLI{" "}
                    <strong>{updateInfo?.cli.latestLabel || "новая сборка"}</strong>
                  </span>
                </div>
                <div className="update-banner-actions">
                  <button
                    className="btn btn-sm btn-primary"
                    disabled={updatingCli}
                    onClick={handleUpdateCliFromBanner}
                  >
                    {updatingCli ? (
                      <Loader2 size={12} className="spin" />
                    ) : (
                      <Download size={12} />
                    )}
                    <span>{updatingCli ? "Обновление..." : "Обновить"}</span>
                  </button>
                  {!updatingCli && updateInfo?.cli.latestId && (
                    <button
                      className="btn btn-sm"
                      onClick={() => {
                        setCliUpdateError(null);
                        handleSkipUpdate("cli", updateInfo.cli.latestId!);
                      }}
                      title="Не предлагать обновление на эту версию CLI при запуске"
                    >
                      Не обновлять
                    </button>
                  )}
                  {!updatingCli && !updateInfo?.cli.latestId && cliUpdateError && (
                    <button
                      className="icon-btn"
                      style={{ padding: 4 }}
                      onClick={() => setCliUpdateError(null)}
                      title="Скрыть"
                    >
                      <X size={14} />
                    </button>
                  )}
                </div>
              </div>

              {updatingCli && cliUpdateProgress && (
                <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                  <div className="inline-row" style={{ justifyContent: "space-between", fontSize: 11.5 }}>
                    <span style={{ color: "var(--text-muted)" }}>{cliUpdateProgress.message}</span>
                    {cliUpdateProgress.percent !== null && (
                      <span style={{ color: "#4ade80", fontWeight: 500 }}>
                        {cliUpdateProgress.percent}%
                      </span>
                    )}
                  </div>
                  <div className="progress-track">
                    <div
                      className="progress-fill"
                      style={{
                        width:
                          cliUpdateProgress.percent !== null
                            ? `${cliUpdateProgress.percent}%`
                            : "40%",
                      }}
                    />
                  </div>
                </div>
              )}

              {cliUpdateError && !updatingCli && (
                <div style={{ color: "#fca5a5", fontSize: 11.5 }}>
                  Ошибка обновления CLI: {cliUpdateError}
                </div>
              )}
            </div>
          )}
        </div>
      )}

      {/* Profile Selector */}
      <div>
        <div className="section-label">
          <span>Профиль подключения</span>
          {activeSummary && (
            <span style={{ fontSize: 11.5, color: "var(--text-dim)" }}>
              {activeSummary.profile.protocol}
            </span>
          )}
        </div>
        <div className="profile-row">
          <div className="select-wrap">
            <select
              className="select-control"
              value={selectedProfileId}
              onChange={(e) => handleSelectProfile(e.target.value)}
              disabled={isBusy || profiles.length === 0}
            >
              {profiles.length === 0 ? (
                <option value="">Нет профилей — нажмите «+»</option>
              ) : (
                profiles.map((p) => (
                  <option key={p.profile.id} value={p.profile.id}>
                    {p.profile.name}
                  </option>
                ))
              )}
            </select>
            <ChevronDown size={18} className="select-chevron" />
          </div>

          <button
            className="square-btn"
            disabled={isBusy || !activeSummary}
            title="Редактировать профиль и сертификаты"
            onClick={() =>
              activeSummary &&
              setProfileModal({
                open: true,
                isNew: false,
                summary: activeSummary,
              })
            }
          >
            <Pencil size={16} />
          </button>

          <button
            className="square-btn"
            disabled={isBusy}
            title="Добавить новый профиль"
            onClick={() => setProfileModal({ open: true, isNew: true })}
          >
            <Plus size={18} />
          </button>
        </div>
      </div>

      {/* Certificates Status */}
      {activeSummary ? (
        <div
          className="cert-status-line"
          onClick={() =>
            !isBusy &&
            setProfileModal({
              open: true,
              isNew: false,
              summary: activeSummary,
            })
          }
          title={activeSummary.certStatus.details.join("\n")}
        >
          {activeSummary.certStatus.ok ? (
            <>
              <CheckCircle2 size={17} className="cert-ok" />
              <span className="cert-status-text">
                {activeSummary.certStatus.statusText}
              </span>
            </>
          ) : (
            <>
              <AlertTriangle size={17} className="cert-warn" />
              <span className="cert-status-text" style={{ color: "#fde68a" }}>
                {activeSummary.certStatus.statusText}
              </span>
            </>
          )}
        </div>
      ) : (
        <div
          className="cert-status-line"
          onClick={() => setProfileModal({ open: true, isNew: true })}
        >
          <AlertTriangle size={16} className="cert-warn" />
          <span className="cert-status-text" style={{ color: "var(--text-muted)" }}>
            Добавьте профиль и настройте сертификаты
          </span>
        </div>
      )}

      {/* Routing & DNS Card */}
      <section className="card">
        <div className="card-title">Маршрутизация</div>
        <div className="radio-group">
          <div
            className={`radio-item ${!activeSummary || isBusy ? "disabled" : ""}`}
            onClick={() =>
              activeSummary &&
              !isBusy &&
              handleQuickRoutingChange("server", activeSummary.profile.splitDns)
            }
          >
            <span
              className={`radio-dot ${
                activeSummary?.profile.routingMode === "server" ? "checked" : ""
              }`}
            />
            <span>Серверная</span>
          </div>

          <div>
            <div
              className={`radio-item ${!activeSummary || isBusy ? "disabled" : ""}`}
              onClick={() =>
                activeSummary &&
                !isBusy &&
                handleQuickRoutingChange(
                  "allowedOnly",
                  activeSummary.profile.splitDns
                )
              }
            >
              <span
                className={`radio-dot ${
                  !activeSummary ||
                  activeSummary.profile.routingMode === "allowedOnly"
                    ? "checked"
                    : ""
                }`}
              />
              <span>Только разрешённые сети</span>
            </div>

            <button
              className="routes-subline"
              disabled={!activeSummary}
              onClick={() =>
                activeSummary && setRoutesModal({ open: true, tab: "routes" })
              }
              title="Открыть редактор routes.txt"
            >
              <span>
                routes.txt — список CIDR
                {activeSummary ? ` (${activeSummary.routesCount})` : ""}
              </span>
            </button>
          </div>
        </div>

        <div className="dns-section">
          <div className="card-title" style={{ marginBottom: 10 }}>
            DNS
          </div>
          <div className="dns-row">
            <div
              className={`checkbox-item ${!activeSummary || isBusy ? "disabled" : ""}`}
              onClick={() =>
                activeSummary &&
                !isBusy &&
                handleQuickRoutingChange(
                  activeSummary.profile.routingMode,
                  !activeSummary.profile.splitDns
                )
              }
            >
              <span
                className={`check-box ${
                  !activeSummary || activeSummary.profile.splitDns ? "checked" : ""
                }`}
              >
                {(!activeSummary || activeSummary.profile.splitDns) && (
                  <Check size={12} strokeWidth={3} />
                )}
              </span>
              <span>Split DNS</span>
            </div>

            {activeSummary && (
              <button
                className="link-btn"
                onClick={() => setRoutesModal({ open: true, tab: "dns" })}
              >
                домены ({activeSummary.dnsDomainsCount})
              </button>
            )}
          </div>
        </div>
      </section>

      {/* Primary Action Button */}
      <button
        className={buttonClass}
        onClick={handleConnectToggle}
        disabled={snapshot.status === "disconnecting"}
      >
        {(snapshot.status === "connecting" ||
          snapshot.status === "waitingMfa" ||
          snapshot.status === "disconnecting") && (
          <Loader2 size={16} className="spin" />
        )}
        <span>{buttonLabel}</span>
      </button>

      {/* Connection Log */}
      <section className="log-section">
        <div className="log-header">
          <span>Журнал подключения</span>
          <div className="inline-row" style={{ gap: 4 }}>
            <button
              className={`icon-btn ${config.verboseLogging ? "active" : ""}`}
              style={{
                fontFamily: "Cascadia Code, Consolas, monospace",
                fontSize: 11,
                padding: "3px 7px",
              }}
              disabled={isBusy}
              onClick={handleToggleVerbose}
              title="Режим подробного вывода OpenConnect (-vvvv), пишется также в connection.log"
            >
              -vvvv
            </button>
            <button
              className={`icon-btn ${showConsole ? "active" : ""}`}
              onClick={() => setShowConsole((s) => !s)}
              title="CLI команда и ручной ввод в консоль OpenConnect"
            >
              <Terminal size={15} />
            </button>
          </div>
        </div>

        {showConsole && (
          <ConsoleDrawer
            commandPreview={snapshot.commandPreview}
            canSendInput={isBusy}
            onSendInput={(txt) => api.sendConsoleInput(txt).catch(() => {})}
            onClearLogs={() => api.clearLogs().catch(() => {})}
          />
        )}

        <div
          className="log-box"
          ref={logBoxRef}
          onScroll={handleLogScroll}
        >
          {logs.map((entry, idx) => (
            <div
              key={entry.seq > 0 ? entry.seq : `local-${idx}`}
              className={`log-line log-${entry.level}`}
            >
              {entry.timestamp && (
                <span className="log-time">{entry.timestamp}</span>
              )}
              <span>{entry.message}</span>
            </div>
          ))}
        </div>

        {!isAtBottom && (
          <button
            className="scroll-down-btn"
            onClick={scrollToBottom}
            title="Вниз"
          >
            <ArrowDown size={14} />
          </button>
        )}
      </section>

      {/* Modals */}
      {profileModal.open && (
        <ProfileModal
          isNew={profileModal.isNew}
          initialProfile={
            profileModal.isNew || !profileModal.summary
              ? createEmptyProfile()
              : profileModal.summary.profile
          }
          initialSecrets={
            profileModal.isNew || !profileModal.summary
              ? { hasVpnPassword: false, hasKeyPassword: false }
              : profileModal.summary.secrets
          }
          onClose={() => setProfileModal({ open: false, isNew: false })}
          onSaved={async (savedId) => {
            setProfileModal({ open: false, isNew: false });
            await api.setActiveProfile(savedId).catch(() => {});
            await refreshData(savedId);
          }}
          onDeleted={async () => {
            setProfileModal({ open: false, isNew: false });
            await refreshData();
          }}
        />
      )}

      {showSettings && (
        <SettingsModal
          config={config}
          onClose={() => setShowSettings(false)}
          onSaved={(saved) => {
            setConfig(saved);
            setShowSettings(false);
          }}
        />
      )}

      {routesModal.open && activeSummary && (
        <RoutesEditorModal
          profileId={activeSummary.profile.id}
          profileName={activeSummary.profile.name}
          initialTab={routesModal.tab}
          onClose={() => setRoutesModal({ open: false, tab: "routes" })}
          onSaved={async () => {
            setRoutesModal({ open: false, tab: "routes" });
            await refreshData(activeSummary.profile.id);
          }}
        />
      )}

      {mfaPrompt && (
        <MfaModal
          prompt={mfaPrompt}
          submitting={mfaSubmitting}
          onSubmit={handleSubmitMfa}
          onCancel={handleCancelMfa}
        />
      )}

      {snapshot.awaitingConfirmation && !mfaPrompt && !waitModalDismissed && (
        <ActionWaitModal
          profileName={connectingProfileName}
          detail={snapshot.statusDetail}
          onCancel={handleCancelMfa}
          onDismiss={() => setWaitModalDismissed(true)}
        />
      )}

      {missingCliPath && (
        <DownloadCliModal
          expectedPath={missingCliPath}
          onClose={() => setMissingCliPath(null)}
          onOpenSettings={() => {
            setMissingCliPath(null);
            setShowSettings(true);
          }}
          onInstalled={() => {
            refreshData();
          }}
        />
      )}
    </div>
  );
}
