use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use masta_core::{ActionProposal, EventEnvelope};
use masta_engine::{Engine, EngineError};
use masta_tools::Policy;
use serde::Deserialize;
use std::path::Path as FsPath;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

const POLICY_PATH: &str = "config/policy.toml";
const STORE_PATH: &str = "data/masta.db";
const BIND_ADDR: &str = "127.0.0.1:7331";

struct AppState {
    engine: Mutex<Engine>,
}

#[derive(Deserialize)]
struct SubmitPrompt {
    prompt: String,
}

#[derive(Deserialize)]
struct ApprovalBody {
    approved: bool,
}

fn load_policy() -> Policy {
    match std::fs::read_to_string(POLICY_PATH) {
        Ok(text) => match toml::from_str::<Policy>(&text) {
            Ok(policy) => policy,
            Err(e) => {
                eprintln!("policy.toml invalide ({e}), utilisation de Policy::default()");
                Policy::default()
            }
        },
        Err(_) => Policy::default(),
    }
}

#[tokio::main]
async fn main() {
    if let Some(parent) = FsPath::new(STORE_PATH).parent() {
        std::fs::create_dir_all(parent).expect("création du dossier data impossible");
    }
    let engine = Engine::open(STORE_PATH, load_policy()).expect("ouverture moteur impossible");
    let state = Arc::new(AppState {
        engine: Mutex::new(engine),
    });

    let app = Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/events", post(create_event))
        .route("/proposals/:id/approve", post(approve_proposal))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(BIND_ADDR)
        .await
        .expect("bind 127.0.0.1:7331 impossible");
    println!("mastad listening on http://{BIND_ADDR}");
    axum::serve(listener, app).await.expect("erreur serveur");
}

async fn create_event(
    State(state): State<Arc<AppState>>,
    Json(body): Json<SubmitPrompt>,
) -> Result<Json<ActionProposal>, StatusCode> {
    let event = EventEnvelope::from_cli_prompt(body.prompt);
    let engine = state
        .engine
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let proposal = engine
        .propose(&event)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NO_CONTENT)?;
    Ok(Json(proposal))
}

async fn approve_proposal(
    State(state): State<Arc<AppState>>,
    Path(id): Path<Uuid>,
    Json(body): Json<ApprovalBody>,
) -> Result<Response, StatusCode> {
    let engine = state
        .engine
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let proposal = engine
        .get_proposal(id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    match engine.execute_proposal(&proposal, body.approved) {
        Ok(receipt) => Ok(Json(receipt).into_response()),
        // Anti-rejeu : la proposition a déjà un reçu → 409 + reçu existant.
        Err(EngineError::AlreadyExecuted(receipt)) => {
            let mut res = Json(receipt).into_response();
            *res.status_mut() = StatusCode::CONFLICT;
            Ok(res)
        }
        Err(_) => Err(StatusCode::INTERNAL_SERVER_ERROR),
    }
}
