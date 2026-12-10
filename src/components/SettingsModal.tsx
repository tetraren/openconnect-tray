import React, { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Check, Download, FolderOpen, Loader2, RefreshCw, ShieldAlert, X } from "lucide-react";
import { api } from "../api";
import type { CliDownloadProgress, GlobalConfig, OpenConnectCheckResult } from "../types";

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
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    api.getPortableRoot().then(setPortableRoot).catch(() => {});
    api.checkOpenconnectBinary(config.openconnectPath).then(setCheckResult).catch(() => {});
    const unlisten = listen<CliDownloadProgress>("cli-download-progress", (ev) => {
      setDownloadProgress(ev.payload);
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

  const handleCheck = async () => {
    const res = await api.checkOpenconnectBinary(draft.openconnectPath);
    setCheckResult(res);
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
          <div className="modal-title">Настройки приложения</div>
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
              />
              <button className="btn" onClick={handlePickExe} disabled={downloadingCli}>
                <FolderOpen size={14} /> Обзор
              </button>
              <button className="btn" onClick={handleCheck} disabled={downloadingCli} title="Проверить версию">
                <RefreshCw size={14} />
              </button>
            </div>
            <div className="inline-row" style={{ marginTop: 4 }}>
              <button
                className="btn btn-sm"
                onClick={handleDownloadCli}
                disabled={downloadingCli}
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
            {downloadError && (
              <div className="badge badge-red" style={{ padding: "6px 8px", borderRadius: 6 }}>
                {downloadError}
              </div>
            )}
          </div>

          {checkResult && (
            <div className="hint-box" style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <div style={{ color: checkResult.exists && !checkResult.error ? "#4ade80" : "#f87171", fontWeight: 500 }}>
                {checkResult.exists && !checkResult.error
                  ? checkResult.versionLine || "OpenConnect найден"
                  : checkResult.error || "Файл не найден"}
              </div>
              <div style={{ fontSize: 11, color: "var(--text-dim)", wordBreak: "break-all" }}>
                Путь: {checkResult.resolvedPath}
              </div>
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
