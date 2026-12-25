# M.A.S.T.A.

> *Module d'Assistance Stratégique et Tactique Automatisé* — *Multi-node Autonomous System & Terminal Assistant*

Agent système **local, autonome et gouverné par des règles de sécurité strictes**, écrit en Rust.

M.A.S.T.A. est un assistant personnel d'administration système, de diagnostic réseau et de supervision (« JARVIS » souverain). Contrairement aux agents qui exécutent directement des commandes générées par une IA, M.A.S.T.A. impose une **séparation stricte entre la prise de décision, la validation humaine et l'exécution sandboxée** — budget 0 €, matériel modeste, aucune dépendance cloud obligatoire.

## Architecture du workspace

Workspace Rust modulaire — **7 crates indépendantes** :

| Crate | Rôle |
|---|---|
| `masta-core` | Les 3 contrats : `EventEnvelope`, `ActionProposal`, `ExecutionReceipt` |
| `masta-tools` | Outils palier 0 en lecture seule, encapsulés par `config/policy.toml` |
| `masta-store` | Persistance SQLite (`events`, `proposals`, `audit_logs`, WAL) |
| `masta-brain` | Cerveau déterministe à règles (`RuleBrain`), sans hallucination |
| `masta-engine` | Orchestrateur `brain → store → tools`, approbation + anti-rejeu |
| `masta-cli` | Binaire `masta` — mode interactif terminal |
| `masta-daemon` | Binaire `mastad` — API HTTP locale `127.0.0.1:7331` (axum/tokio) |

## Flux d'exécution

```
Capture → Normalisation → Cerveau → Connexion au monde → Restitution
   │           │             │              │                │
 Event      EventEnvelope   ActionProposal  ToolExecutor   ExecutionReceipt
(événement)  (contrat 1)     (contrat 2)    (policy check)   (contrat 3)
                                │                │
                          validation y/n    audit_logs SQLite
                          (humain requis)   + correlation_id
```

Chaque interaction porte un **`correlation_id`** qui relie l'événement d'origine, la proposition et le reçu final — traçabilité complète dans SQLite.

## Ce qui est fonctionnel (Palier 0)

- **Contrats & traçabilité** : chaque échange est persisté (`events`, `proposals`, `audit_logs`) avec index sur `correlation_id`.
- **Anti-rejeu** : une proposition ne produit qu'un seul reçu — index unique SQLite + `409 Conflict` côté daemon.
- **Outils lecture seule** (`masta-tools`) :
  - `SysMetrics` — charge CPU (`/proc/loadavg`) et mémoire (`/proc/meminfo`).
  - `FsReadTail` — dernières lignes d'un fichier, racines autorisées uniquement (`/var/log`, `/tmp`), protection traversée `..` par canonisation des chemins.
  - `NetProbe` — test TCP avec timeout, hôtes/ports en liste blanche (`127.0.0.1`, `localhost`, ports `80, 443, 7331, 8080, 11434`).
- **Policy explicite** (`config/policy.toml`) : racines, hôtes, ports, limites lignes/octets — **jamais d'exécution sans validation**.
- **Double mode** : même `masta-engine` consommé par la CLI interactive et le daemon HTTP.
- **Tests** : `cargo test --workspace` — refus de chemins hors racines, ports interdits, cycle complet approbation/refus, anti-rejeu.

## Démarrage rapide

### Prérequis

- Rust + Cargo ([rustup](https://rustup.rs))
- Linux (ou Termux sur Android)

### Installation & tests

```bash
git clone https://github.com/Jovialngandu/m.a.s.t.a.git
cd m.a.s.t.a
cargo test --workspace
```

### CLI interactive

```bash
cargo run -p masta-cli -- "pourquoi la ram bug trop"
```

Sortie :

```text
proposition: SysMetrics
args: {}
risk_level: Low
rationale: Diagnostic système en lecture seule (charge, RAM, disponibilité).
exécuter ? [y/N] y
status: Ok
summary: {"loadavg":"0.39 0.57 0.87 2/1343 220722","mem_available_mib":2661,"mem_total_mib":7583}
duration_ms: 0
correlation_id: 77dc240a-2f17-4ecb-abd4-9c3778c0bbeb
```

### Daemon HTTP (`mastad`)

```bash
cargo run -p masta-daemon
# mastad listening on http://127.0.0.1:7331
```

```bash
# Santé
curl http://127.0.0.1:7331/health

# Soumettre une demande → ActionProposal
curl -X POST http://127.0.0.1:7331/events \
  -H "Content-Type: application/json" \
  -d '{"prompt":"pourquoi le serveur est lent ?"}'

# Approuver / refuser (équivalent du y/n) → ExecutionReceipt
curl -X POST http://127.0.0.1:7331/proposals/<proposal_id>/approve \
  -H "Content-Type: application/json" \
  -d '{"approved":true}'
# → 200 + reçu, ou 409 + reçu existant si déjà exécutée (anti-rejeu)
```

Le daemon et la CLI partagent le même `data/masta.db` (SQLite en mode WAL) : les deux peuvent tourner ensemble sans verrou.

## Politique de sécurité

- **Lecture seule au palier 0** : aucun outil n'écrit, ne supprime ni n'exécute de commande shell.
- **Listes blanches** : fichiers limités aux racines autorisées, réseau limité aux hôtes/ports déclarés.
- **Approbation humaine obligatoire** : `requires_approval` sur chaque proposition ; le refus est tracé comme le consentement.
- **Bind local strict** : le daemon n'écoute que sur `127.0.0.1:7331`, jamais `0.0.0.0`.

## Feuille de route (paliers)

1. **Routage intelligent léger** — BM25 / SQLite FTS5 : catalogue d'actions indexé, Top 3 propositions en un clic.
2. **Accès distant sécurisé** — daemon exposé via Tailscale (chiffrement), toujours bind local.
3. **Compagnon mobile React Native** — Speech-to-Text local, validation tactile, Text-to-Speech.
4. **Cerveau hybride à la demande** — bascule temporaire vers un LLM déporté (Kaggle + tunnel), repli automatique sur BM25.
5. **Supervision proactive & vision** — capteur caméra (OpenCV, reconnaissance faciale locale) émettant des événements vers `masta-engine`.

## Licence

MIT
