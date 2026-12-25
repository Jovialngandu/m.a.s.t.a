use chrono::Utc;
use masta_brain::RuleBrain;
use masta_core::{ActionProposal, EventEnvelope, ExecutionReceipt, ExecutionStatus};
use masta_store::{Store, StoreError};
use masta_tools::{Policy, ToolError, ToolExecutor};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("store: {0}")]
    Store(#[from] StoreError),
    #[error("outil: {0}")]
    Tool(#[from] ToolError),
    #[error("proposition déjà exécutée")]
    AlreadyExecuted(ExecutionReceipt),
}

/// Moteur M.A.S.T.A. : orchestre brain -> store -> tools.
/// Point d'entrée unique consommé par la CLI et le daemon.
pub struct Engine {
    brain: RuleBrain,
    executor: ToolExecutor,
    store: Store,
}

impl Engine {
    pub fn new(store: Store, policy: Policy) -> Self {
        Self {
            brain: RuleBrain,
            executor: ToolExecutor::new(policy),
            store,
        }
    }

    /// Ouvre un store fichier (WAL) et construit le moteur.
    pub fn open(store_path: impl AsRef<std::path::Path>, policy: Policy) -> Result<Self, EngineError> {
        Ok(Self::new(Store::open(store_path)?, policy))
    }

    /// Enregistre l'événement, demande une proposition au brain,
    /// la persiste si elle existe. Retourne `None` si aucune règle ne matche.
    pub fn propose(&self, event: &EventEnvelope) -> Result<Option<ActionProposal>, EngineError> {
        self.store.insert_event(event)?;
        match self.brain.propose(event) {
            Some(proposal) => {
                self.store.insert_proposal(&proposal)?;
                Ok(Some(proposal))
            }
            None => Ok(None),
        }
    }

    /// Exécute une proposition déjà persistée.
    /// `approved = false` produit un receipt `Denied` tracé, sans toucher aux outils.
    /// Anti-rejeu : une proposition ne produit qu'un seul reçu.
    pub fn execute_proposal(
        &self,
        proposal: &ActionProposal,
        approved: bool,
    ) -> Result<ExecutionReceipt, EngineError> {
        // Pré-check : rejeu séquentiel → pas de ré-exécution de l'outil.
        if let Some(existing) = self
            .store
            .get_receipt_by_proposal(proposal.proposal_id)?
        {
            return Err(EngineError::AlreadyExecuted(existing));
        }

        let receipt = if approved {
            self.executor.execute(
                proposal.proposal_id,
                proposal.correlation_id,
                &proposal.tool,
                &proposal.args,
            )?
        } else {
            ExecutionReceipt {
                receipt_id: Uuid::new_v4(),
                proposal_id: proposal.proposal_id,
                correlation_id: proposal.correlation_id,
                status: ExecutionStatus::Denied,
                summary: "exécution refusée : approbation non accordée".into(),
                output_ref: None,
                duration_ms: 0,
                executed_at: Utc::now(),
            }
        };
        // Filet de sécurité : si deux exécutions concurrentes passent le pré-check,
        // l'index unique sur audit_logs(proposal_id) rejette le second insert.
        match self.store.insert_receipt(&receipt) {
            Ok(()) => Ok(receipt),
            Err(e) => match self.store.get_receipt_by_proposal(proposal.proposal_id)? {
                Some(existing) => Err(EngineError::AlreadyExecuted(existing)),
                None => Err(e.into()),
            },
        }
    }

    /// Relit une proposition persistée (validation y/n en CLI comme en daemon).
    pub fn get_proposal(
        &self,
        proposal_id: uuid::Uuid,
    ) -> Result<Option<ActionProposal>, EngineError> {
        Ok(self.store.get_proposal(proposal_id)?)
    }

    /// (events, proposals, audit_logs) — utilitaire de test et de diagnostic.
    pub fn counts(&self) -> Result<(i64, i64, i64), EngineError> {
        Ok(self.store.counts()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use masta_core::EventEnvelope;
    use masta_store::Store;
    use masta_tools::Policy;

    fn engine() -> Engine {
        Engine::new(Store::in_memory().unwrap(), Policy::default())
    }

    #[test]
    fn cycle_complet_avec_approbation() {
        let engine = engine();
        let event = EventEnvelope::from_cli_prompt("pourquoi le serveur est lent ?");

        let proposal = engine.propose(&event).unwrap().unwrap();
        let receipt = engine.execute_proposal(&proposal, true).unwrap();

        assert_eq!(receipt.status, ExecutionStatus::Ok);
        assert_eq!(engine.counts().unwrap(), (1, 1, 1));
    }

    #[test]
    fn anti_rejeu_seconde_execution_refusee() {
        let engine = engine();
        let event = EventEnvelope::from_cli_prompt("pourquoi le serveur est lent ?");
        let proposal = engine.propose(&event).unwrap().unwrap();

        let first = engine.execute_proposal(&proposal, true).unwrap();

        // Second approve sur le même proposal_id : pas de ré-exécution, pas de 2e reçu.
        match engine.execute_proposal(&proposal, true) {
            Err(EngineError::AlreadyExecuted(existing)) => {
                assert_eq!(existing.receipt_id, first.receipt_id);
            }
            other => panic!("attendu AlreadyExecuted, obtenu {other:?}"),
        }
        assert_eq!(engine.counts().unwrap(), (1, 1, 1));
    }

    #[test]
    fn execution_refusee_sans_approbation() {
        let engine = engine();
        let event = EventEnvelope::from_cli_prompt("pourquoi le serveur est lent ?");

        let proposal = engine.propose(&event).unwrap().unwrap();
        let receipt = engine.execute_proposal(&proposal, false).unwrap();

        assert_eq!(receipt.status, ExecutionStatus::Denied);
        // Le refus est quand même tracé dans audit_logs.
        assert_eq!(engine.counts().unwrap(), (1, 1, 1));
    }
}
