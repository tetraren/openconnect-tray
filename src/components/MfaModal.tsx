import React, { useEffect, useMemo, useRef, useState } from "react";
import { Check, Eye, EyeOff, KeyRound, Send } from "lucide-react";
import type { MfaPromptEvent } from "../types";

interface MfaModalProps {
  prompt: MfaPromptEvent;
  submitting?: boolean;
  onSubmit: (response: string, rememberChoice: boolean) => void;
  onCancel: () => void;
}

export const MfaModal: React.FC<MfaModalProps> = ({
  prompt,
  submitting = false,
  onSubmit,
  onCancel,
}) => {
  const hasChoices = prompt.choices.length > 0;

  const [selectedChoice, setSelectedChoice] = useState<string>(
    prompt.choices[0]?.value ?? ""
  );
  const [rememberChoice, setRememberChoice] = useState(false);

  const [value, setValue] = useState("");
  const [showSecret, setShowSecret] = useState(!prompt.isSecret);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    setSelectedChoice(prompt.choices[0]?.value ?? "");
    setRememberChoice(false);
    setValue("");
    setShowSecret(!prompt.isSecret);
    if (!hasChoices) {
      setTimeout(() => inputRef.current?.focus(), 40);
    }
  }, [prompt.promptId, prompt.isSecret, hasChoices, prompt.choices]);

  // On step 1 (choice picker), strip duplicate "1: TOTP" / "2: Avanpost..." lines from header text
  const headerContext = useMemo(() => {
    if (!hasChoices) return prompt.contextLines;
    const choiceLabels = new Set(prompt.choices.map((c) => c.label.trim().toLowerCase()));
    const filtered = prompt.contextLines.filter((line) => {
      const t = line.trim().toLowerCase();
      if (choiceLabels.has(t)) return false;
      // Also hide raw "1: ..." lines already represented as radio options
      return !prompt.choices.some((c) => t.startsWith(`${c.value.toLowerCase()}:`));
    });
    return filtered;
  }, [hasChoices, prompt.contextLines, prompt.choices]);

  const modalTitle = useMemo(() => {
    if (hasChoices) return "Выбор способа аутентификации";
    const lower = prompt.promptLabel.toLowerCase();
    if (lower.includes("enter 'yes'")) return "Подтверждение сертификата сервера";
    if (lower.includes("username") || lower.includes("login") || lower.includes("логин")) {
      return "Ввод имени пользователя";
    }
    if (
      lower.includes("pass phrase") ||
      lower.includes("passphrase") ||
      lower.includes("password") ||
      lower.includes("пароль")
    ) {
      return "Ввод пароля";
    }
    return "Ввод кода подтверждения";
  }, [hasChoices, prompt.promptLabel]);

  const inputPlaceholder = useMemo(() => {
    const lower = prompt.promptLabel.toLowerCase();
    if (lower.includes("enter 'yes'")) return "Введите yes";
    if (lower.includes("username") || lower.includes("login") || lower.includes("логин")) {
      return "Введите логин";
    }
    if (
      lower.includes("pass phrase") ||
      lower.includes("passphrase") ||
      lower.includes("password") ||
      lower.includes("пароль")
    ) {
      return "Введите пароль";
    }
    return "Введите код / PIN";
  }, [prompt.promptLabel]);

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    if (submitting) return;
    if (hasChoices) {
      if (!selectedChoice) return;
      onSubmit(selectedChoice, rememberChoice);
      return;
    }
    if (!value && !prompt.allowEmptyEnter) return;
    onSubmit(value, false);
  };

  return (
    <div className="modal-backdrop">
      <div className="modal" style={{ maxWidth: 460 }}>
        <div className="modal-header">
          <div className="modal-title" style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <KeyRound size={16} color="#fbbf24" />
            <span>{modalTitle}</span>
          </div>
        </div>

        <form onSubmit={handleSubmit}>
          <div className="modal-body">
            {headerContext.length > 0 && (
              <div className="mfa-context">{headerContext.join("\n")}</div>
            )}

            {hasChoices ? (
              /* Диалог 1: только переключатели выбора фактора + галка «Запомнить ответ» */
              <>
                <div className="mfa-choices">
                  {prompt.choices.map((ch) => {
                    const isSelected = selectedChoice === ch.value;
                    return (
                      <button
                        key={ch.value}
                        type="button"
                        className={`mfa-choice-btn ${isSelected ? "selected" : ""}`}
                        onClick={() => !submitting && setSelectedChoice(ch.value)}
                        onDoubleClick={() => !submitting && onSubmit(ch.value, rememberChoice)}
                        disabled={submitting}
                      >
                        <span className={`radio-dot ${isSelected ? "checked" : ""}`} />
                        <span>{ch.label}</span>
                      </button>
                    );
                  })}
                </div>

                <label className="checkbox-item" style={{ fontSize: 13, marginTop: 4 }}>
                  <span
                    className={`check-box ${rememberChoice ? "checked" : ""}`}
                    onClick={() => setRememberChoice((v) => !v)}
                  >
                    {rememberChoice && <Check size={12} strokeWidth={3} />}
                  </span>
                  <span onClick={() => setRememberChoice((v) => !v)}>
                    Запомнить ответ для этого профиля
                  </span>
                </label>
              </>
            ) : (
              /* Диалог 2: только поле ввода кода / PIN (когда сервер запросил ввод) */
              <div className="field">
                <label className="field-label">{prompt.promptLabel}</label>
                <div className="inline-row">
                  <input
                    ref={inputRef}
                    className="input"
                    type={showSecret ? "text" : "password"}
                    placeholder={inputPlaceholder}
                    value={value}
                    onChange={(e) => setValue(e.target.value)}
                  />
                  {prompt.isSecret && (
                    <button
                      type="button"
                      className="btn btn-sm"
                      onClick={() => setShowSecret((s) => !s)}
                    >
                      {showSecret ? <EyeOff size={14} /> : <Eye size={14} />}
                    </button>
                  )}
                </div>
              </div>
            )}
          </div>

          <div className="modal-footer">
            <button type="button" className="btn btn-danger" onClick={onCancel}>
              Отменить подключение
            </button>
            <button
              type="submit"
              className="btn btn-primary"
              disabled={submitting || (hasChoices && !selectedChoice)}
            >
              <Send size={14} />{" "}
              {submitting ? "Отправка..." : hasChoices ? "Продолжить" : "Отправить"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};
