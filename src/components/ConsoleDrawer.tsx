import React, { useState } from "react";
import { Check, Copy, Send, Trash2 } from "lucide-react";

interface ConsoleDrawerProps {
  commandPreview: string | null;
  canSendInput: boolean;
  onSendInput: (text: string) => void;
  onClearLogs: () => void;
}

export const ConsoleDrawer: React.FC<ConsoleDrawerProps> = ({
  commandPreview,
  canSendInput,
  onSendInput,
  onClearLogs,
}) => {
  const [input, setInput] = useState("");
  const [copied, setCopied] = useState(false);

  const handleCopy = async () => {
    if (!commandPreview) return;
    try {
      await navigator.clipboard.writeText(commandPreview);
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch {
      // ignore clipboard errors
    }
  };

  const handleSend = (e: React.FormEvent) => {
    e.preventDefault();
    if (!canSendInput) return;
    onSendInput(input);
    setInput("");
  };

  return (
    <div className="console-drawer">
      <div className="inline-row" style={{ justifyContent: "space-between" }}>
        <span style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
          Консоль OpenConnect (CLI & ручной ввод)
        </span>
        <div className="inline-row">
          {commandPreview && (
            <button className="btn btn-sm" onClick={handleCopy}>
              {copied ? <Check size={12} color="#4ade80" /> : <Copy size={12} />}
              {copied ? "Скопировано" : "Команда"}
            </button>
          )}
          <button className="btn btn-sm" onClick={onClearLogs}>
            <Trash2 size={12} /> Очистить
          </button>
        </div>
      </div>

      {commandPreview && <div className="cmd-preview">{commandPreview}</div>}

      <form className="inline-row" onSubmit={handleSend}>
        <input
          className="input"
          style={{ fontSize: 12, padding: "6px 8px" }}
          placeholder={
            canSendInput
              ? "Ручной ввод в ConPTY (например, код MFA или Enter)..."
              : "Подключитесь, чтобы отправлять ввод в консоль"
          }
          value={input}
          onChange={(e) => setInput(e.target.value)}
          disabled={!canSendInput}
        />
        <button className="btn btn-sm" type="submit" disabled={!canSendInput}>
          <Send size={12} />
        </button>
      </form>
    </div>
  );
};
