import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  ArrowDown,
  Check,
  CheckCircle2,
  ChevronDown,
  Loader2,
  Pencil,
  Plus,
  Settings,
  Shield,
  Terminal,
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
  type ConnectionSnapshot,
  type GlobalConfig,
  type LogEvent,
  type MfaPromptEvent,
  type ProfileSummary,
  type RoutingMode,
} from "./types";

const INITIAL_LOGS: LogEvent[] = [
  { timestamp: "", level: "info", message: "Ready." },
  { timestamp: "", level: "info", message: "VPN engine: OpenConnect CLI" },
  { timestamp: "", level: "info", message: "Waiting for connection..." },
];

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
  });
  const [logs, setLogs] = useState<LogEvent[]>(INITIAL_LOGS);
  const [mfaPrompt, setMfaPrompt] = useState<MfaPromptEvent | null>(null);
  const [waitModalDismissed, setWaitModalDismissed] = useState(false);

  const [showConsole, setShowConsole] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [missingCliPath, setMissingCliPath] = useState<string | null>(null);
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
          timestamp: new Date().toLocaleTimeString(),
          level: "error",
          message: `Ошибка загрузки конфигурации: ${String(e)}`,
        },
      ]);
    }
  }, []);

  useEffect(() => {
    refreshData();

    // Check whether openconnect.exe is present on startup; offer to download into cli\ if missing
    api
      .checkOpenconnectBinary()
      .then((res) => {
        if (!res.exists) {
          setMissingCliPath(res.resolvedPath);
        }
      })
      .catch(() => {});

    const unlistenLog = listen<LogEvent>("vpn-log", (ev) => {
      setLogs((prev) => {
        const next = prev.length > 600 ? prev.slice(prev.length - 500) : prev;
        return [...next, ev.payload];
      });
    });

    const unlistenStatus = listen<ConnectionSnapshot>("vpn-status", (ev) => {
      setSnapshot(ev.payload);
    });

    const unlistenMfa = listen<MfaPromptEvent>("mfa-prompt", (ev) => {
      setMfaPrompt(ev.payload);
    });

    const unlistenMfaClear = listen("mfa-clear", () => {
      setMfaPrompt(null);
    });

    const unlistenProfilesUpdated = listen<string>("profiles-updated", (ev) => {
      refreshData(ev.payload);
    });

    return () => {
      unlistenLog.then((f) => f());
      unlistenStatus.then((f) => f());
      unlistenMfa.then((f) => f());
      unlistenMfaClear.then((f) => f());
      unlistenProfilesUpdated.then((f) => f());
    };
  }, [refreshData]);

  useEffect(() => {
    if (!snapshot.awaitingConfirmation) {
      setWaitModalDismissed(false);
    }
  }, [snapshot.awaitingConfirmation]);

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
          timestamp: new Date().toLocaleTimeString(),
          level: "error",
          message: String(e),
        },
      ]);
    }
  };

  const handleSubmitMfa = async (response: string, rememberChoice: boolean) => {
    if (!mfaPrompt) return;
    const pid = mfaPrompt.promptId;
    setMfaPrompt(null);
    try {
      await api.submitMfa(pid, response, rememberChoice);
    } catch (e) {
      setLogs((prev) => [
        ...prev,
        {
          timestamp: new Date().toLocaleTimeString(),
          level: "error",
          message: `Ошибка отправки MFA: ${String(e)}`,
        },
      ]);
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
            onClearLogs={() => setLogs(INITIAL_LOGS)}
          />
        )}

        <div
          className="log-box"
          ref={logBoxRef}
          onScroll={handleLogScroll}
        >
          {logs.map((entry, idx) => (
            <div key={idx} className={`log-line log-${entry.level}`}>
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
