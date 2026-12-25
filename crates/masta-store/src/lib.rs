use masta_core::{ActionProposal, EventEnvelope, ExecutionReceipt};
use rusqlite::{params, Connection};
use std::path::Path;
use thiserror::Error;
use uuid::Uuid;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS events (
    event_id TEXT PRIMARY KEY,
    correlation_id TEXT NOT NULL,
    source TEXT NOT NULL,
    event_type TEXT NOT NULL,
    content TEXT NOT NULL,
    timestamp TEXT NOT NULL,
    payload TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_events_correlation ON events(correlation_id);

CREATE TABLE IF NOT EXISTS proposals (
    proposal_id TEXT PRIMARY KEY,
    correlation_id TEXT NOT NULL,
    tool TEXT NOT NULL,
    risk_level TEXT NOT NULL,
    requires_approval INTEGER NOT NULL,
    rationale TEXT NOT NULL,
    created_at TEXT NOT NULL,
    payload TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_proposals_correlation ON proposals(correlation_id);

CREATE TABLE IF NOT EXISTS audit_logs (
    receipt_id TEXT PRIMARY KEY,
    proposal_id TEXT NOT NULL,
    correlation_id TEXT NOT NULL,
    status TEXT NOT NULL,
    summary TEXT NOT NULL,
    duration_ms INTEGER NOT NULL,
    executed_at TEXT NOT NULL,
    payload TEXT NOT NULL
);
-- Une proposition ne peut produire qu'un seul reçu (anti-rejeu).
CREATE UNIQUE INDEX IF NOT EXISTS idx_audit_proposal_unique ON audit_logs(proposal_id);
CREATE INDEX IF NOT EXISTS idx_audit_correlation ON audit_logs(correlation_id);
";

/// Vue d'audit complète d'un échange : tous les contrats partageant un correlation_id.
#[derive(Debug, Default)]
pub struct CorrelationTrail {
    pub events: Vec<EventEnvelope>,
    pub proposals: Vec<ActionProposal>,
    pub receipts: Vec<ExecutionReceipt>,
}

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("erreur sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("erreur sérialisation json: {0}")]
    Json(#[from] serde_json::Error),
}

/// Store SQLite local : events, proposals, audit_logs.
/// Chaque contrat est conservé en JSON complet (`payload`) + colonnes indexées pour les requêtes.
pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    pub fn in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self, StoreError> {
        // WAL + busy_timeout : le daemon et la CLI peuvent partager le fichier
        // sans "database is locked" sur des écritures courtes concurrentes.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn })
    }

    pub fn insert_event(&self, event: &EventEnvelope) -> Result<(), StoreError> {
        let v = serde_json::to_value(event)?;
        let payload = serde_json::to_string(event)?;
        self.conn.execute(
            "INSERT INTO events
             (event_id, correlation_id, source, event_type, content, timestamp, payload)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                event.event_id.to_string(),
                event.correlation_id.to_string(),
                v["source"].as_str().unwrap_or("unknown"),
                v["event_type"].as_str().unwrap_or("unknown"),
                event.content,
                event.timestamp.to_rfc3339(),
                payload,
            ],
        )?;
        Ok(())
    }

    pub fn insert_proposal(&self, proposal: &ActionProposal) -> Result<(), StoreError> {
        let v = serde_json::to_value(proposal)?;
        let payload = serde_json::to_string(proposal)?;
        self.conn.execute(
            "INSERT INTO proposals
             (proposal_id, correlation_id, tool, risk_level, requires_approval,
              rationale, created_at, payload)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                proposal.proposal_id.to_string(),
                proposal.correlation_id.to_string(),
                v["tool"].as_str().unwrap_or("unknown"),
                v["risk_level"].as_str().unwrap_or("unknown"),
                proposal.requires_approval as i64,
                proposal.rationale,
                proposal.created_at.to_rfc3339(),
                payload,
            ],
        )?;
        Ok(())
    }

    pub fn insert_receipt(&self, receipt: &ExecutionReceipt) -> Result<(), StoreError> {
        let v = serde_json::to_value(receipt)?;
        let payload = serde_json::to_string(receipt)?;
        self.conn.execute(
            "INSERT INTO audit_logs
             (receipt_id, proposal_id, correlation_id, status, summary,
              duration_ms, executed_at, payload)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                receipt.receipt_id.to_string(),
                receipt.proposal_id.to_string(),
                receipt.correlation_id.to_string(),
                v["status"].as_str().unwrap_or("unknown"),
                receipt.summary,
                receipt.duration_ms as i64,
                receipt.executed_at.to_rfc3339(),
                payload,
            ],
        )?;
        Ok(())
    }

    /// Relit une proposition depuis `payload` (désérialisée) — utilisé pour la
    /// validation y/n avant exécution, en CLI comme en daemon.
    pub fn get_proposal(&self, proposal_id: Uuid) -> Result<Option<ActionProposal>, StoreError> {
        match self.conn.query_row(
            "SELECT payload FROM proposals WHERE proposal_id = ?1",
            params![proposal_id.to_string()],
            |r| r.get::<_, String>(0),
        ) {
            Ok(payload) => Ok(Some(serde_json::from_str(&payload)?)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Reçu existant pour une proposition (anti-rejeu / idempotence).
    pub fn get_receipt_by_proposal(
        &self,
        proposal_id: Uuid,
    ) -> Result<Option<ExecutionReceipt>, StoreError> {
        match self.conn.query_row(
            "SELECT payload FROM audit_logs WHERE proposal_id = ?1",
            params![proposal_id.to_string()],
            |r| r.get::<_, String>(0),
        ) {
            Ok(payload) => Ok(Some(serde_json::from_str(&payload)?)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Tous les contrats liés à un `correlation_id` — vue d'audit d'un échange complet.
    pub fn list_by_correlation(
        &self,
        correlation_id: Uuid,
    ) -> Result<CorrelationTrail, StoreError> {
        let cid = correlation_id.to_string();
        Ok(CorrelationTrail {
            events: self.payloads("SELECT payload FROM events WHERE correlation_id = ?1", &cid)?,
            proposals: self
                .payloads("SELECT payload FROM proposals WHERE correlation_id = ?1", &cid)?,
            receipts: self
                .payloads("SELECT payload FROM audit_logs WHERE correlation_id = ?1", &cid)?,
        })
    }

    fn payloads<T: serde::de::DeserializeOwned>(
        &self,
        sql: &str,
        correlation_id: &str,
    ) -> Result<Vec<T>, StoreError> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params![correlation_id], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(serde_json::from_str(&row?)?);
        }
        Ok(out)
    }

    /// Nombre de lignes par table : (events, proposals, audit_logs).
    pub fn counts(&self) -> Result<(i64, i64, i64), StoreError> {
        let events: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM events", [], |r| r.get(0))?;
        let proposals: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM proposals", [], |r| r.get(0))?;
        let audit: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM audit_logs", [], |r| r.get(0))?;
        Ok((events, proposals, audit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use masta_core::{ExecutionStatus, RiskLevel, ToolName};
    use serde_json::json;
    use uuid::Uuid;

    #[test]
    fn round_trip_des_trois_contrats() {
        let store = Store::in_memory().unwrap();

        let event = EventEnvelope::from_cli_prompt("status de la machine");
        let correlation_id = event.correlation_id;

        let proposal = ActionProposal {
            proposal_id: Uuid::new_v4(),
            correlation_id,
            tool: ToolName::SysMetrics,
            args: json!({}),
            rationale: "demande utilisateur".into(),
            risk_level: RiskLevel::Low,
            requires_approval: false,
            created_at: chrono::Utc::now(),
        };

        let receipt = ExecutionReceipt {
            receipt_id: Uuid::new_v4(),
            proposal_id: proposal.proposal_id,
            correlation_id,
            status: ExecutionStatus::Ok,
            summary: "{\"loadavg\":\"0.1\"}".into(),
            output_ref: None,
            duration_ms: 3,
            executed_at: chrono::Utc::now(),
        };

        store.insert_event(&event).unwrap();
        store.insert_proposal(&proposal).unwrap();
        store.insert_receipt(&receipt).unwrap();

        assert_eq!(store.counts().unwrap(), (1, 1, 1));

        // get_proposal : relit le contrat complet depuis payload.
        let fetched = store.get_proposal(proposal.proposal_id).unwrap().unwrap();
        assert_eq!(fetched.correlation_id, correlation_id);
        assert_eq!(fetched.tool, ToolName::SysMetrics);
        assert!(store.get_proposal(Uuid::new_v4()).unwrap().is_none());

        // list_by_correlation : la trace complète de l'échange.
        let trail = store.list_by_correlation(correlation_id).unwrap();
        assert_eq!(trail.events.len(), 1);
        assert_eq!(trail.proposals.len(), 1);
        assert_eq!(trail.receipts.len(), 1);
    }
}
