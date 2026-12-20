import React, { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  Check,
  Download,
  ExternalLink,
  FolderOpen,
  Loader2,
  RefreshCw,
  ShieldAlert,
  X,
} from "lucide-react";
import { api } from "../api";
import type {
  CliDownloadProgress,
  GlobalConfig,
  OpenConnectCheckResult,
  UpdateCheckResult,
} from "../types";

interface SettingsModalProps {
  config: GlobalConfig;
  onClose: () => void;
  onSaved: (cfg: GlobalConfig) => void;
}

export const SettingsModal: React.FC<SettingsModalProps> = ({
  config,
  onClose,
  onSaved,
}) => {
  const [draft, setDraft] = useState<GlobalConfig>({ ...config });
  const [portableRoot, setPortableRoot] = useState("");
  const [checkResult, setCheckResult] = useState<OpenConnectCheckResult | null>(null);
  const [downloadingCli, setDownloadingCli] = useState(false);
  const [downloadProgress, setDownloadProgress] = useState<CliDownloadProgress | null>(null);
  const [downloadError, setDownloadError] = useState<string | null>(null);
  const [cleanupMsg, setCleanupMsg] = useState<string | null>(null);
  const [appVersion, setAppVersion] = useState<string>("");
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [updateResult, setUpdateResult] = useState<UpdateCheckResult | null>(null);
  const [updatingCli, setUpdatingCli] = useState(false);
  const [cliUpdateProgress, setCliUpdateProgress] = useState<CliDownloadProgress | null>(null);
  const [cliUpdateError, setCliUpdateError] = useState<string | null>(null);
  const [cliUpdateSuccess, setCliUpdateSuccess] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    api.getPortableRoot().then(setPortableRoot).catch(() => {});
    api.getAppVersion().then(setAppVersion).catch(() => {});
    api
      .getCachedUpdate()
      .then((u) => {
        if (
          u &&
          ((u.app.updateAvailable && !u.app.skipped) ||
            (u.cli.updateAvailable && !u.cli.skipped))
        ) {
          setUpdateResult(u);
        }
      })
      .catch(() => {});
    api.checkOpenconnectBinary(config.openconnectPath).then(setCheckResult).catch(() => {});
    const unlisten = listen<CliDownloadProgress>("cli-download-progress", (ev) => {
      setDownloadProgress(ev.payload);
      setCliUpdateProgress(ev.payload);
    });
    return () => {
      unlisten.then((f) => f());
    };
  }, [config.openconnectPath]);

  const handleDownloadCli = async () => {
    setDownloadingCli(true);
    setDownloadError(null);
    setDownloadProgress({
      stage: "starting",
      downloadedBytes: 0,
      totalBytes: null,
      percent: null,
      message: "Подключение к репозиторию OpenConnect...",
    });
    try {
      const res = await api.downloadOpenconnectCli();
      setDraft((prev) => ({ ...prev, openconnectPath: "" }));
      setCheckResult(res);
    } catch (e) {
      setDownloadError(String(e));
    } finally {
      setDownloadingCli(false);
    }
  };

  const handlePickExe = async () => {
    const selected = await api.pickFile("Выберите openconnect.exe", [
      { name: "Executable", extensions: ["exe"] },
    ]);
    if (selected) {
      setDraft((prev) => ({ ...prev, openconnectPath: selected }));
      const res = await api.checkOpenconnectBinary(selected);
      setCheckResult(res);
    }
  };

  const handlePathBlur = () => {
    api
      .checkOpenconnectBinary(draft.openconnectPath)
      .then(setCheckResult)
      .catch(() => {});
  };

  const handleForceCleanup = async () => {
    try {
      const logs = await api.forceCleanupNetwork();
      setCleanupMsg(
        logs.length > 0 ? logs.join(" · ") : "Активных маршрутов/NRPT-правил для очистки не найдено."
      );
    } catch (e) {
      setCleanupMsg(`Ошибка: ${String(e)}`);
    }
  };

  const handleCheckUpdatesNow = async () => {
    setCheckingUpdate(true);
    setCliUpdateError(null);
    setCliUpdateSuccess(null);
    try {
      const res = await api.checkForUpdates();
      setUpdateResult(res);
    } catch (e) {
      setUpdateResult({
        app: {
          currentVersion: appVersion || "0.0.0",
          latestVersion: null,
          updateAvailable: false,
          skipped: false,
          releaseUrl: "https://github.com/tetraren/openconnect-tray/releases",
          releaseName: null,
          error: String(e),
        },
        cli: {
          installed: false,
          currentVersion: null,
          latestId: null,
          latestLabel: null,
          updateAvailable: false,
          skipped: false,
          error: String(e),
        },
        checkedAtMs: Date.now(),
      });
    } finally {
      setCheckingUpdate(false);
    }
  };

  const handleUpdateCliNow = async () => {
    setUpdatingCli(true);
    setCliUpdateError(null);
    setCliUpdateSuccess(null);
    setCliUpdateProgress({
      stage: "disconnecting",
      downloadedBytes: 0,
      totalBytes: null,
      percent: null,
      message: "Подготовка к обновлению OpenConnect CLI...",
    });
    try {
      const res = await api.updateOpenconnectCli();
      setCheckResult(res);
      setCliUpdateSuccess(res.versionLine || "OpenConnect CLI обновлён");
      const refreshed = await api.getCachedUpdate().catch(() => null);
      if (refreshed) {
        setUpdateResult(refreshed);
      }
    } catch (e) {
      setCliUpdateError(String(e));
    } finally {
      setUpdatingCli(false);
    }
  };

  const handleSave = async () => {
    setSaving(true);
    try {
      const saved = await api.saveGlobalConfig(draft);
      onSaved(saved);
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal" onClick={(e) => e.stopPropagation()}>
        <div className="modal-header">
          <div className="modal-title" style={{ display: "flex", alignItems: "baseline", gap: 8 }}>
            <span>Настройки приложения</span>
            {appVersion && (
              <span style={{ fontSize: 12, fontWeight: 400, color: "var(--text-dim)" }}>
                v{appVersion}
              </span>
            )}
          </div>
          <button className="icon-btn" onClick={onClose}>
            <X size={16} />
          </button>
        </div>

        <div className="modal-body">
          <div className="field">
            <label className="field-label">
              Путь к openconnect.exe (пусто = ./cli/openconnect.exe)
            </label>
            <div className="inline-row">
              <input
                className="input"
                placeholder="cli\openconnect.exe"
                value={draft.openconnectPath}
                onChange={(e) =>
                  setDraft((prev) => ({ ...prev, openconnectPath: e.target.value }))
                }
                onBlur={handlePathBlur}
              />
              <button className="btn" onClick={handlePickExe} disabled={downloadingCli || updatingCli}>
                <FolderOpen size={14} /> Обзор
              </button>
            </div>
            {(downloadingCli || (checkResult !== null && (!checkResult.exists || Boolean(checkResult.error)))) && (
              <div className="inline-row" style={{ marginTop: 4 }}>
                <button
                  className="btn btn-sm"
                  onClick={handleDownloadCli}
                  disabled={downloadingCli || updatingCli}
                >
                  {downloadingCli ? (
                    <Loader2 size={13} className="spin" />
                  ) : (
                    <Download size={13} />
                  )}
                  <span>
                    {downloadingCli
                      ? downloadProgress?.message || "Загрузка OpenConnect..."
                      : "Скачать OpenConnect CLI в cli\\"}
                  </span>
                </button>
              </div>
            )}
            {downloadError && (
              <div className="badge badge-red" style={{ padding: "6px 8px", borderRadius: 6 }}>
                {downloadError}
              </div>
            )}
          </div>

          {checkResult && (
            <div className="hint-box" style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              {(!checkResult.exists || checkResult.error) && (
                <div style={{ color: "#f87171", fontWeight: 500 }}>
                  {checkResult.error || "Файл не найден"}
                </div>
              )}
              <div style={{ fontSize: 11.5, color: "var(--text-dim)", wordBreak: "break-all" }}>
                Путь: <span style={{ color: "var(--text-muted)" }}>{checkResult.resolvedPath}</span>
              </div>
            </div>
          )}

          <div className="inline-row" style={{ justifyContent: "space-between", gap: 8 }}>
            <label className="checkbox-item" style={{ fontSize: 13 }}>
              <span
                className={`check-box ${draft.checkUpdates ? "checked" : ""}`}
                onClick={() =>
                  setDraft((p) => ({
                    ...p,
                    checkUpdates: !p.checkUpdates,
                  }))
                }
              >
                {draft.checkUpdates && <Check size={12} strokeWidth={3} />}
              </span>
              <span
                onClick={() =>
                  setDraft((p) => ({
                    ...p,
                    checkUpdates: !p.checkUpdates,
                  }))
                }
              >
                Проверять обновления при запуске
              </span>
            </label>

            <button
              className="btn btn-sm"
              style={{ flexShrink: 0 }}
              onClick={handleCheckUpdatesNow}
              disabled={checkingUpdate || updatingCli || downloadingCli}
              title="Проверить наличие новых версий openconnect-tray и openconnect-cli"
            >
              {checkingUpdate ? (
                <Loader2 size={13} className="spin" />
              ) : (
                <RefreshCw size={13} />
              )}
              <span>{checkingUpdate ? "Проверка..." : "Проверить"}</span>
            </button>
          </div>

          {updateResult && (
            <div className="hint-box" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              {/* App update row (always offers update on manual check, even if previously skipped) */}
              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                <div style={{ minWidth: 0 }}>
                  <span style={{ color: "var(--text)", fontWeight: 500 }}>openconnect-tray: </span>
                  {updateResult.app.error ? (
                    <span style={{ color: "#f87171" }}>{updateResult.app.error}</span>
                  ) : updateResult.app.updateAvailable && updateResult.app.latestVersion ? (
                    <span style={{ color: "#4ade80", fontWeight: 500 }}>
                      доступна v{updateResult.app.latestVersion}
                    </span>
                  ) : (
                    <span style={{ color: "var(--text-muted)" }}>
                      актуальная (v{updateResult.app.currentVersion})
                    </span>
                  )}
                </div>
                {updateResult.app.updateAvailable && updateResult.app.latestVersion && (
                  <button
                    className="btn btn-sm btn-primary"
                    style={{ flexShrink: 0 }}
                    onClick={() => api.openExternalUrl(updateResult.app.releaseUrl).catch(() => {})}
                  >
                    <ExternalLink size={12} /> Скачать
                  </button>
                )}
              </div>

              {/* CLI update row */}
              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                <div style={{ minWidth: 0 }}>
                  <span style={{ color: "var(--text)", fontWeight: 500 }}>openconnect-cli: </span>
                  {updateResult.cli.error ? (
                    <span style={{ color: "#f87171" }}>{updateResult.cli.error}</span>
                  ) : !updateResult.cli.installed ? (
                    <span style={{ color: "#fbbf24" }}>не установлен</span>
                  ) : updateResult.cli.updateAvailable ? (
                    <span style={{ color: "#4ade80", fontWeight: 500 }}>
                      доступна {updateResult.cli.latestLabel || "новая сборка"}
                    </span>
                  ) : (
                    <span style={{ color: "var(--text-muted)" }}>
                      актуальная{updateResult.cli.latestLabel ? ` (${updateResult.cli.latestLabel})` : ""}
                    </span>
                  )}
                </div>
                {updateResult.cli.installed && updateResult.cli.updateAvailable && (
                  <button
                    className="btn btn-sm btn-primary"
                    style={{ flexShrink: 0 }}
                    disabled={updatingCli || downloadingCli}
                    onClick={handleUpdateCliNow}
                  >
                    {updatingCli ? (
                      <Loader2 size={12} className="spin" />
                    ) : (
                      <Download size={12} />
                    )}
                    <span>{updatingCli ? "Обновление..." : "Обновить"}</span>
                  </button>
                )}
              </div>

              {updatingCli && cliUpdateProgress && (
                <div style={{ display: "flex", flexDirection: "column", gap: 5 }}>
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

              {cliUpdateSuccess && !updatingCli && (
                <div style={{ color: "#4ade80", fontSize: 11.5 }}>
                  Обновлено: {cliUpdateSuccess}
                </div>
              )}

              {cliUpdateError && !updatingCli && (
                <div style={{ color: "#f87171", fontSize: 11.5 }}>
                  Ошибка обновления CLI: {cliUpdateError}
                </div>
              )}
            </div>
          )}

          <label className="checkbox-item" style={{ fontSize: 13 }}>
            <span
              className={`check-box ${draft.minimizeToTrayOnClose ? "checked" : ""}`}
              onClick={() =>
                setDraft((p) => ({
                  ...p,
                  minimizeToTrayOnClose: !p.minimizeToTrayOnClose,
                }))
              }
            >
              {draft.minimizeToTrayOnClose && <Check size={12} strokeWidth={3} />}
            </span>
            <span
              onClick={() =>
                setDraft((p) => ({
                  ...p,
                  minimizeToTrayOnClose: !p.minimizeToTrayOnClose,
                }))
              }
            >
              Сворачивать в системный трей при закрытии и сворачивании окна
            </span>
          </label>

          <label className="checkbox-item" style={{ fontSize: 13 }}>
            <span
              className={`check-box ${draft.verboseLogging ? "checked" : ""}`}
              onClick={() =>
                setDraft((p) => ({
                  ...p,
                  verboseLogging: !p.verboseLogging,
                }))
              }
            >
              {draft.verboseLogging && <Check size={12} strokeWidth={3} />}
            </span>
            <span
              onClick={() =>
                setDraft((p) => ({
                  ...p,
                  verboseLogging: !p.verboseLogging,
                }))
              }
            >
              Подробный режим OpenConnect (-vvvv) + запись в connection.log
            </span>
          </label>

          <div style={{ borderTop: "1px solid var(--border)", paddingTop: 12, display: "flex", flexDirection: "column", gap: 8 }}>
            <span className="field-label">Аварийное восстановление сети</span>
            <button className="btn btn-danger" onClick={handleForceCleanup}>
              <ShieldAlert size={14} /> Принудительно очистить маршруты и NRPT Split DNS
            </button>
            {cleanupMsg && <div className="hint-box">{cleanupMsg}</div>}
          </div>

          {portableRoot && (
            <div className="hint-box" style={{ fontSize: 11.5 }}>
              Portable-каталог: <span style={{ color: "var(--text)" }}>{portableRoot}</span>
            </div>
          )}
        </div>

        <div className="modal-footer">
          <div />
          <div className="inline-row">
            <button className="btn" onClick={onClose}>
              Отмена
            </button>
            <button className="btn btn-primary" onClick={handleSave} disabled={saving}>
              Сохранить
            </button>
          </div>
        </div>
      </div>
    </div>
  );
};
