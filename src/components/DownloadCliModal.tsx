import React, { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { CheckCircle2, Download, FolderOpen, Loader2, X } from "lucide-react";
import { api } from "../api";
import type { CliDownloadProgress, OpenConnectCheckResult } from "../types";

interface DownloadCliModalProps {
  expectedPath: string;
  onClose: () => void;
  onOpenSettings: () => void;
  onInstalled: (result: OpenConnectCheckResult) => void;
}

export const DownloadCliModal: React.FC<DownloadCliModalProps> = ({
  expectedPath,
  onClose,
  onOpenSettings,
  onInstalled,
}) => {
  const [downloading, setDownloading] = useState(false);
  const [progress, setProgress] = useState<CliDownloadProgress | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [doneResult, setDoneResult] = useState<OpenConnectCheckResult | null>(null);

  useEffect(() => {
    const unlisten = listen<CliDownloadProgress>("cli-download-progress", (ev) => {
      setProgress(ev.payload);
    });
    return () => {
      unlisten.then((f) => f());
    };
  }, []);

  const handleDownload = async () => {
    setDownloading(true);
    setError(null);
    setProgress({
      stage: "starting",
      downloadedBytes: 0,
      totalBytes: null,
      percent: null,
      message: "Подключение к репозиторию OpenConnect...",
    });
    try {
      const res = await api.downloadOpenconnectCli();
      setDoneResult(res);
      onInstalled(res);
    } catch (e) {
      setError(String(e));
    } finally {
      setDownloading(false);
    }
  };

  return (
    <div className="modal-backdrop">
      <div className="modal" style={{ maxWidth: 470 }}>
        <div className="modal-header">
          <div className="modal-title" style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <Download size={16} color="#22c55e" />
            <span>OpenConnect CLI не найден</span>
          </div>
          {!downloading && (
            <button className="icon-btn" onClick={onClose} title="Закрыть">
              <X size={16} />
            </button>
          )}
        </div>

        <div className="modal-body">
          {!doneResult ? (
            <>
              <div style={{ fontSize: 13.5, color: "var(--text)" }}>
                Не найден <code>openconnect.exe</code>. Скачать официальную сборку OpenConnect
                (MinGW64 / GnuTLS + Wintun) из Git-репозитория и распаковать в папку{" "}
                <code>cli\</code>?
              </div>

              <div className="hint-box" style={{ fontSize: 11.5, wordBreak: "break-all" }}>
                Ожидаемый путь: <span style={{ color: "var(--text)" }}>{expectedPath}</span>
              </div>

              {downloading && progress && (
                <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                  <div className="inline-row" style={{ justifyContent: "space-between", fontSize: 12 }}>
                    <span style={{ color: "var(--text-muted)" }}>{progress.message}</span>
                    {progress.percent !== null && (
                      <span style={{ color: "#4ade80", fontWeight: 500 }}>
                        {progress.percent}%
                      </span>
                    )}
                  </div>
                  <div className="progress-track">
                    <div
                      className="progress-fill"
                      style={{
                        width:
                          progress.percent !== null ? `${progress.percent}%` : "45%",
                      }}
                    />
                  </div>
                </div>
              )}

              {error && (
                <div className="badge badge-red" style={{ padding: "8px 10px", borderRadius: 7 }}>
                  {error}
                </div>
              )}
            </>
          ) : (
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <div className="inline-row" style={{ color: "#4ade80", fontWeight: 500 }}>
                <CheckCircle2 size={18} />
                <span>OpenConnect CLI успешно установлен в папку cli\</span>
              </div>
              {doneResult.versionLine && (
                <div className="hint-box" style={{ color: "var(--text)" }}>
                  {doneResult.versionLine}
                </div>
              )}
            </div>
          )}
        </div>

        <div className="modal-footer">
          {!doneResult ? (
            <>
              <button
                className="btn"
                disabled={downloading}
                onClick={onOpenSettings}
                title="Выбрать уже установленный openconnect.exe вручную"
              >
                <FolderOpen size={14} /> Указать вручную
              </button>
              <div className="inline-row">
                <button className="btn" disabled={downloading} onClick={onClose}>
                  Позже
                </button>
                <button
                  className="btn btn-primary"
                  disabled={downloading}
                  onClick={handleDownload}
                >
                  {downloading ? (
                    <Loader2 size={14} className="spin" />
                  ) : (
                    <Download size={14} />
                  )}
                  <span>{downloading ? "Загрузка..." : "Скачать"}</span>
                </button>
              </div>
            </>
          ) : (
            <>
              <div />
              <button className="btn btn-primary" onClick={onClose}>
                Готово
              </button>
            </>
          )}
        </div>
      </div>
    </div>
  );
};
