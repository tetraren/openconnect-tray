import React, { useEffect, useState } from "react";
import { X } from "lucide-react";
import { api } from "../api";

interface RoutesEditorModalProps {
  profileId: string;
  profileName: string;
  initialTab: "routes" | "dns";
  onClose: () => void;
  onSaved: () => void;
}

export const RoutesEditorModal: React.FC<RoutesEditorModalProps> = ({
  profileId,
  profileName,
  initialTab,
  onClose,
  onSaved,
}) => {
  const [tab, setTab] = useState<"routes" | "dns">(initialTab);
  const [routesText, setRoutesText] = useState("");
  const [dnsText, setDnsText] = useState("");
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    api.getProfileRoutes(profileId).then(setRoutesText).catch(() => {});
    api.getProfileDnsDomains(profileId).then(setDnsText).catch(() => {});
  }, [profileId]);

  const handleSave = async () => {
    setSaving(true);
    try {
      await api.saveProfileRoutes(profileId, routesText);
      await api.saveProfileDnsDomains(profileId, dnsText);
      onSaved();
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal" onClick={(e) => e.stopPropagation()}>
        <div className="modal-header">
          <div className="modal-title">Сети и DNS — {profileName}</div>
          <button className="icon-btn" onClick={onClose}>
            <X size={16} />
          </button>
        </div>

        <div className="modal-body">
          <div className="tabs">
            <button
              className={`tab-btn ${tab === "routes" ? "active" : ""}`}
              onClick={() => setTab("routes")}
            >
              routes.txt (CIDR)
            </button>
            <button
              className={`tab-btn ${tab === "dns" ? "active" : ""}`}
              onClick={() => setTab("dns")}
            >
              dns-domains.txt (Split DNS)
            </button>
          </div>

          {tab === "routes" ? (
            <>
              <div className="hint-box">
                Укажите IPv4-подсети в формате CIDR (например, <code>10.0.0.0/8</code>) или
                отдельные IP-адреса (интерпретируются как <code>/32</code>). Строки с{" "}
                <code>#</code> игнорируются.
              </div>
              <textarea
                className="textarea"
                value={routesText}
                onChange={(e) => setRoutesText(e.target.value)}
                spellCheck={false}
              />
            </>
          ) : (
            <>
              <div className="hint-box">
                Дополнительные домены для Windows NRPT Split DNS (например, <code>.example.com</code>,{" "}
                <code>.corp.local</code>). Домены от VPN-сервера (<code>CISCO_SPLIT_DNS</code> /{" "}
                <code>CISCO_DEF_DOMAIN</code>) добавляются автоматически.
              </div>
              <textarea
                className="textarea"
                value={dnsText}
                onChange={(e) => setDnsText(e.target.value)}
                spellCheck={false}
              />
            </>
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
