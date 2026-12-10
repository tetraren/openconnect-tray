import React from "react";
import { Loader2, Smartphone, X } from "lucide-react";

interface ActionWaitModalProps {
  profileName: string | null;
  detail: string | null;
  onCancel: () => void;
  onDismiss: () => void;
}

export const ActionWaitModal: React.FC<ActionWaitModalProps> = ({
  profileName,
  detail,
  onCancel,
  onDismiss,
}) => {
  return (
    <div className="modal-backdrop">
      <div className="modal" style={{ maxWidth: 450 }}>
        <div className="modal-header">
          <div className="modal-title" style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <Smartphone size={16} color="#fbbf24" />
            <span>Ожидание подтверждения</span>
          </div>
          <button className="icon-btn" onClick={onDismiss} title="Скрыть окно ожидания">
            <X size={16} />
          </button>
        </div>

        <div className="modal-body">
          {profileName && (
            <div style={{ fontSize: 12.5, color: "var(--text-muted)" }}>
              Профиль: <strong style={{ color: "var(--text)" }}>{profileName}</strong>
            </div>
          )}

          <div style={{ fontSize: 13.5, color: "var(--text)", lineHeight: 1.55 }}>
            Сервер ожидает подтверждения входа. Подтвердите запрос в вашем аутентификаторе
            (например, нажмите <strong>«Принять»</strong> на телефоне).
          </div>

          <div
            className="hint-box"
            style={{
              display: "flex",
              alignItems: "center",
              gap: 10,
              color: "#fde68a",
              borderColor: "rgba(245, 158, 11, 0.35)",
              background: "rgba(245, 158, 11, 0.08)",
            }}
          >
            <Loader2 size={15} className="spin" style={{ flexShrink: 0 }} />
            <span>{detail || "Ожидание подтверждения в аутентификаторе..."}</span>
          </div>
        </div>

        <div className="modal-footer">
          <button type="button" className="btn btn-danger" onClick={onCancel}>
            Отменить подключение
          </button>
          <button type="button" className="btn" onClick={onDismiss}>
            Скрыть
          </button>
        </div>
      </div>
    </div>
  );
};
