use crate::{
    AppState,
    error::AppError,
    fetcher::{PublicFetcher, SNIPPET_LIMIT},
};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;
use url::Url;
use uuid::Uuid;

#[derive(Clone)]
pub(crate) struct SnippetStore {
    inner: Arc<DashMap<String, Snippet>>,
    fetcher: PublicFetcher,
    ttl: Duration,
}

#[derive(Clone)]
pub(crate) struct Snippet {
    pub(crate) source: String,
    pub(crate) definitions_url: Url,
    updated_at: Instant,
}

impl SnippetStore {
    pub(crate) fn new(fetcher: PublicFetcher, ttl: Duration) -> Self {
        Self {
            inner: Arc::new(DashMap::new()),
            fetcher,
            ttl,
        }
    }

    pub(crate) fn spawn_cleanup(&self) {
        let store = self.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(60 * 60));

            loop {
                interval.tick().await;
                store.remove_expired();
            }
        });
    }

    pub(crate) async fn create_from_urls(
        &self,
        definitions_url: &str,
        template_url: &str,
    ) -> Result<String, AppError> {
        let definitions_url = self
            .fetcher
            .parse_https_url(definitions_url, "definitions")?;
        let template_url = self.fetcher.parse_https_url(template_url, "template")?;

        self.fetcher.fetch_definitions(&definitions_url).await?;
        let source = self.fetcher.fetch_template(&template_url).await?;
        enforce_snippet_limit(&source)?;

        Ok(self.insert(source, definitions_url))
    }

    pub(crate) async fn recover(
        &self,
        source: String,
        definitions_url: &str,
    ) -> Result<String, AppError> {
        enforce_snippet_limit(&source)?;
        let definitions_url = self
            .fetcher
            .parse_https_url(definitions_url, "definitions")?;
        self.fetcher.fetch_definitions(&definitions_url).await?;

        Ok(self.insert(source, definitions_url))
    }

    pub(crate) fn get(&self, id: &str) -> Result<Snippet, AppError> {
        let Some(snippet) = self.inner.get(id) else {
            return Err(AppError::not_found("snippet not found"));
        };

        if snippet.updated_at.elapsed() >= self.ttl {
            drop(snippet);
            self.inner.remove(id);
            return Err(AppError::not_found("snippet expired"));
        }

        Ok(snippet.clone())
    }

    pub(crate) fn update(&self, id: &str, source: String) -> Result<(), AppError> {
        enforce_snippet_limit(&source)?;

        let Some(mut snippet) = self.inner.get_mut(id) else {
            return Err(AppError::not_found("snippet not found"));
        };

        if snippet.updated_at.elapsed() >= self.ttl {
            drop(snippet);
            self.inner.remove(id);
            return Err(AppError::not_found("snippet expired"));
        }

        snippet.source = source;
        snippet.updated_at = Instant::now();
        Ok(())
    }

    pub(crate) async fn fetch_definitions(&self, url: &Url) -> Result<String, AppError> {
        self.fetcher.fetch_definitions(url).await
    }

    fn insert(&self, source: String, definitions_url: Url) -> String {
        let id = Uuid::new_v4().simple().to_string();

        self.inner.insert(
            id.clone(),
            Snippet {
                source,
                definitions_url,
                updated_at: Instant::now(),
            },
        );

        id
    }

    fn remove_expired(&self) {
        let expired_ids: Vec<String> = self
            .inner
            .iter()
            .filter(|snippet| snippet.updated_at.elapsed() >= self.ttl)
            .map(|snippet| snippet.key().clone())
            .collect();

        for id in expired_ids {
            if let Some(snippet) = self.inner.get(&id) {
                if snippet.updated_at.elapsed() < self.ttl {
                    continue;
                }
            }

            self.inner.remove(&id);
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CreateSnippetRequest {
    definitions_url: String,
    template_url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecoverSnippetRequest {
    source: String,
    definitions_url: String,
}

#[derive(Deserialize)]
pub(crate) struct UpdateSnippetRequest {
    source: String,
}

#[derive(Serialize)]
pub(crate) struct CreateSnippetResponse {
    id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GetSnippetResponse {
    source: String,
    definitions_url: String,
}

pub(crate) async fn create_snippet(
    State(state): State<Arc<AppState>>,
    Json(request): Json<CreateSnippetRequest>,
) -> Result<Json<CreateSnippetResponse>, AppError> {
    let id = state
        .snippets
        .create_from_urls(&request.definitions_url, &request.template_url)
        .await?;

    Ok(Json(CreateSnippetResponse { id }))
}

pub(crate) async fn recover_snippet(
    State(state): State<Arc<AppState>>,
    Json(request): Json<RecoverSnippetRequest>,
) -> Result<Json<CreateSnippetResponse>, AppError> {
    let id = state
        .snippets
        .recover(request.source, &request.definitions_url)
        .await?;

    Ok(Json(CreateSnippetResponse { id }))
}

pub(crate) async fn get_snippet(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<GetSnippetResponse>, AppError> {
    let snippet = state.snippets.get(&id)?;

    Ok(Json(GetSnippetResponse {
        source: snippet.source,
        definitions_url: snippet.definitions_url.to_string(),
    }))
}

pub(crate) async fn update_snippet(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(request): Json<UpdateSnippetRequest>,
) -> Result<StatusCode, AppError> {
    state.snippets.update(&id, request.source)?;
    Ok(StatusCode::NO_CONTENT)
}

fn enforce_snippet_limit(source: &str) -> Result<(), AppError> {
    if source.len() > SNIPPET_LIMIT {
        return Err(AppError::payload_too_large(format!(
            "snippet exceeds the {} byte limit",
            SNIPPET_LIMIT
        )));
    }

    Ok(())
}
