use chrono::Utc;
use masta_core::{ActionProposal, EventEnvelope, RiskLevel, ToolName};
use serde_json::json;
use uuid::Uuid;

pub struct RuleBrain;

impl RuleBrain {
    /// Propose un outil en lecture seule à partir du texte normalisé.
    /// Retourne `None` si aucune règle claire ne correspond (pas d'invention).
    pub fn propose(&self, event: &EventEnvelope) -> Option<ActionProposal> {
        let text = event.content.to_lowercase();

        // 1. Sondage réseau (ex. "probe 127.0.0.1:8080", "ping localhost:11434")
        if let Some((host, port)) = extract_host_port(&text) {
            return Some(ActionProposal {
                proposal_id: Uuid::new_v4(),
                correlation_id: event.correlation_id,
                tool: ToolName::NetProbe,
                args: json!({ "host": host, "port": port }),
                rationale: format!("Détection d'une cible réseau ({host}:{port}) dans la demande."),
                risk_level: RiskLevel::Medium,
                requires_approval: true,
                created_at: Utc::now(),
            });
        }

        // 2. Lecture de log / fichier (ex. "tail /var/log/syslog", "log /tmp/test.log")
        if let Some(path) = extract_path(&text) {
            return Some(ActionProposal {
                proposal_id: Uuid::new_v4(),
                correlation_id: event.correlation_id,
                tool: ToolName::FsReadTail,
                args: json!({ "path": path, "lines": 50 }),
                rationale: format!("Lecture des dernières lignes de {path} demandée."),
                risk_level: RiskLevel::Low,
                requires_approval: true,
                created_at: Utc::now(),
            });
        }

        // 3. Métriques système par défaut sur mots-clés de diagnostic
        let sys_keywords = [
            "lent", "ram", "mémoire", "memoire", "cpu", "load", "charge", "status", "état",
            "etat", "santé", "sante", "serveur", "machine",
        ];
        if sys_keywords.iter().any(|k| text.contains(k)) {
            return Some(ActionProposal {
                proposal_id: Uuid::new_v4(),
                correlation_id: event.correlation_id,
                tool: ToolName::SysMetrics,
                args: json!({}),
                rationale: "Diagnostic système en lecture seule (charge, RAM, disponibilité).".into(),
                risk_level: RiskLevel::Low,
                requires_approval: true,
                created_at: Utc::now(),
            });
        }

        None
    }
}

fn extract_path(text: &str) -> Option<String> {
    for token in text.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ':'));
        if cleaned.starts_with("/var/log/") || cleaned.starts_with("/tmp/") {
            return Some(cleaned.to_string());
        }
    }
    None
}

fn extract_host_port(text: &str) -> Option<(String, u16)> {
    for token in text.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';'));
        if let Some((host, port_str)) = cleaned.rsplit_once(':') {
            if !host.is_empty() && !host.contains('/') {
                if let Ok(port) = port_str.parse::<u16>() {
                    return Some((host.to_string(), port));
                }
            }
        }
    }
    None
}
