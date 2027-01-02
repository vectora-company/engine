//! Mídia no chat: referências sem binário, classificação pelos bytes,
//! capability por modalidade e decisão por parte.
//!
//! O consumidor guarda os bytes (um [`MediaStore`] endereçado por conteúdo) e
//! entrega à Engine só referências. Antes de enviar ao provider, a Engine
//! reidrata os bytes, confere o digest e escolhe, para cada parte, um destes
//! modos: nativo, imagem (páginas ou quadros já derivados pelo consumidor),
//! texto ou referência. A decisão é devolvida como registro auditável, sem o
//! conteúdo da mídia.

use std::{collections::BTreeMap, sync::Arc};

pub const DEFAULT_MAX_MEDIA_BYTES: u64 = 20 * 1024 * 1024;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::types::{ContentPart, ImageUrl};

/// Tipo de mídia, decidido pelos bytes e não pelo MIME ou pela extensão.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Image,
    Audio,
    Video,
    /// PDF e formatos Office ou ODF.
    Document,
    /// Texto legível (UTF-8 sem bytes nulos).
    Text,
    /// Qualquer outro conteúdo.
    File,
}

impl MediaKind {
    /// Rótulo curto usado nas formas textuais.
    pub fn label(self) -> &'static str {
        match self {
            Self::Image => "imagem",
            Self::Audio => "áudio",
            Self::Video => "vídeo",
            Self::Document => "documento",
            Self::Text => "texto",
            Self::File => "arquivo",
        }
    }

    /// Embrulha a mídia na variante de [`ContentPart`] correspondente. Texto
    /// legível viaja como `File`, com o conteúdo na forma textual.
    pub fn into_part(self, media: MediaPart) -> ContentPart {
        match self {
            Self::Image => ContentPart::Image(media),
            Self::Audio => ContentPart::Audio(media),
            Self::Video => ContentPart::Video(media),
            Self::Document => ContentPart::Document(media),
            Self::Text | Self::File => ContentPart::File(media),
        }
    }
}

/// Referência a um asset no store do consumidor. Não carrega bytes.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MediaRef {
    /// Identificador opaco no store do consumidor.
    pub asset_id: String,
    /// Digest SHA-256 do conteúdo, em hexadecimal minúsculo.
    pub sha256: String,
    /// Tipo detectado pelos bytes.
    pub mime_type: String,
    pub size_bytes: u64,
    /// Nome para exibição; nunca é usado como caminho.
    pub name: String,
}

/// Conteúdo de uma parte de mídia.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MediaPart {
    pub media_ref: MediaRef,
    /// Forma textual: texto extraído, transcrição ou nota.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Imagens derivadas (páginas de PDF, quadros de vídeo) geradas pelo
    /// consumidor.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previews: Vec<MediaRef>,
}

impl MediaPart {
    /// Forma textual, ou uma referência com nome, tipo e tamanho.
    pub fn textual_form(&self, kind: MediaKind) -> String {
        match self.text.as_deref().map(str::trim) {
            Some(text) if !text.is_empty() => text.to_owned(),
            _ => self.reference_note(kind),
        }
    }

    /// Nota que só diz que o anexo existe.
    pub fn reference_note(&self, kind: MediaKind) -> String {
        let media = &self.media_ref;
        format!(
            "[{}: {} — {}, {} bytes]",
            kind.label(),
            media.name,
            media.mime_type,
            media.size_bytes
        )
    }
}

/// Mídia inline, montada só na cópia do request enviada ao provider. Os bytes
/// nunca fazem parte do histórico persistido.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct InlineMedia {
    pub kind: MediaKind,
    pub mime_type: String,
    pub name: String,
    /// Conteúdo em base64.
    pub data_base64: String,
}

/// Verified, bounded bytes materialized only for an outbound media operation.
#[doc(hidden)]
pub struct MaterializedMedia {
    pub kind: MediaKind,
    pub mime_type: String,
    pub name: String,
    pub bytes: Vec<u8>,
}

impl InlineMedia {
    pub fn data_url(&self) -> String {
        format!("data:{};base64,{}", self.mime_type, self.data_base64)
    }
}

// ---------------------------------------------------------------------------
// Classificação pelos bytes
// ---------------------------------------------------------------------------

/// Resultado da classificação.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Classified {
    pub kind: MediaKind,
    pub mime_type: String,
}

fn classified(kind: MediaKind, mime_type: &str) -> Classified {
    Classified {
        kind,
        mime_type: mime_type.to_owned(),
    }
}

/// Classifica os bytes. A assinatura do conteúdo prevalece sobre o MIME e a
/// extensão declarados; só texto legível usa o MIME declarado (quando começa
/// com `text/`) para refinar o tipo.
pub fn classify(data: &[u8], declared_mime: Option<&str>) -> Classified {
    if let Some(found) = sniff_binary(data) {
        return found;
    }
    if is_readable_text(data) {
        let mime = declared_mime
            .map(|value| value.split(';').next().unwrap_or(value).trim())
            .filter(|value| value.starts_with("text/") || *value == "application/json")
            .unwrap_or("text/plain");
        return classified(MediaKind::Text, mime);
    }
    classified(MediaKind::File, "application/octet-stream")
}

fn sniff_binary(data: &[u8]) -> Option<Classified> {
    let head = &data[..data.len().min(16)];
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(classified(MediaKind::Image, "image/png"));
    }
    if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(classified(MediaKind::Image, "image/jpeg"));
    }
    if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        return Some(classified(MediaKind::Image, "image/gif"));
    }
    if head.len() >= 12 && &head[..4] == b"RIFF" {
        match &head[8..12] {
            b"WEBP" => return Some(classified(MediaKind::Image, "image/webp")),
            b"WAVE" => return Some(classified(MediaKind::Audio, "audio/wav")),
            _ => {}
        }
    }
    if data[..data.len().min(1024)]
        .windows(5)
        .any(|window| window == b"%PDF-")
    {
        return Some(classified(MediaKind::Document, "application/pdf"));
    }
    if head.starts_with(b"fLaC") {
        return Some(classified(MediaKind::Audio, "audio/flac"));
    }
    if head.starts_with(b"OggS") {
        return Some(classified(MediaKind::Audio, "audio/ogg"));
    }
    if head.starts_with(b"ID3") || (head.len() >= 2 && head[0] == 0xFF && head[1] & 0xE0 == 0xE0) {
        return Some(classified(MediaKind::Audio, "audio/mpeg"));
    }
    if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some(classified(MediaKind::Video, "video/webm"));
    }
    if head.len() >= 12 && &head[4..8] == b"ftyp" {
        return Some(match &head[8..12] {
            b"M4A " | b"M4B " => classified(MediaKind::Audio, "audio/mp4"),
            b"qt  " => classified(MediaKind::Video, "video/quicktime"),
            _ => classified(MediaKind::Video, "video/mp4"),
        });
    }
    if head.starts_with(b"PK\x03\x04") {
        return Some(sniff_zip(data));
    }
    None
}

/// Distingue Office e ODF de um zip qualquer pelos nomes das entradas.
fn sniff_zip(data: &[u8]) -> Classified {
    let window = &data[..data.len().min(4096)];
    let has = |needle: &[u8]| window.windows(needle.len()).any(|chunk| chunk == needle);
    if has(b"word/") {
        return classified(
            MediaKind::Document,
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        );
    }
    if has(b"xl/") {
        return classified(
            MediaKind::Document,
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        );
    }
    if has(b"ppt/") {
        return classified(
            MediaKind::Document,
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        );
    }
    for (needle, mime) in [
        (
            &b"application/vnd.oasis.opendocument.text"[..],
            "application/vnd.oasis.opendocument.text",
        ),
        (
            &b"application/vnd.oasis.opendocument.spreadsheet"[..],
            "application/vnd.oasis.opendocument.spreadsheet",
        ),
        (
            &b"application/vnd.oasis.opendocument.presentation"[..],
            "application/vnd.oasis.opendocument.presentation",
        ),
    ] {
        if has(needle) {
            return classified(MediaKind::Document, mime);
        }
    }
    classified(MediaKind::File, "application/zip")
}

fn is_readable_text(data: &[u8]) -> bool {
    let sample = &data[..data.len().min(8192)];
    if sample.contains(&0) {
        return false;
    }
    match std::str::from_utf8(sample) {
        Ok(_) => true,
        // A amostra pode cortar um caractere multibyte ao meio.
        Err(error) => error.error_len().is_none() && error.valid_up_to() + 4 > sample.len(),
    }
}

/// Digest SHA-256 em hexadecimal minúsculo.
pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

// ---------------------------------------------------------------------------
// Capability por modalidade
// ---------------------------------------------------------------------------

/// Resposta de uma capability.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityState {
    Supported,
    Unsupported,
    /// Sem informação; para o envio nativo vale como não suportado.
    Unknown,
}

impl CapabilityState {
    pub fn is_supported(self) -> bool {
        self == Self::Supported
    }
}

/// Modalidades que um modelo pode aceitar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Modality {
    Vision,
    Pdf,
    AudioInput,
    VideoInput,
    ToolResultImages,
}

/// Capabilities resolvidas de um modelo.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ModalityCapabilities {
    pub vision: CapabilityState,
    pub pdf: CapabilityState,
    pub audio_input: CapabilityState,
    pub video_input: CapabilityState,
    pub tool_result_images: CapabilityState,
}

impl ModalityCapabilities {
    /// Padrão conservador: nada é declarado.
    pub const UNKNOWN: Self = Self {
        vision: CapabilityState::Unknown,
        pdf: CapabilityState::Unknown,
        audio_input: CapabilityState::Unknown,
        video_input: CapabilityState::Unknown,
        tool_result_images: CapabilityState::Unknown,
    };

    pub fn get(&self, modality: Modality) -> CapabilityState {
        match modality {
            Modality::Vision => self.vision,
            Modality::Pdf => self.pdf,
            Modality::AudioInput => self.audio_input,
            Modality::VideoInput => self.video_input,
            Modality::ToolResultImages => self.tool_result_images,
        }
    }
}

/// Capabilities parciais de uma camada; o que falta cai na camada seguinte.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct PartialCapabilities {
    pub vision: Option<CapabilityState>,
    pub pdf: Option<CapabilityState>,
    pub audio_input: Option<CapabilityState>,
    pub video_input: Option<CapabilityState>,
    pub tool_result_images: Option<CapabilityState>,
}

/// Optional per-modality byte ceilings supplied for one provider/model pair.
/// Values represent the transport limit known by the consumer; the global
/// `MediaExecutionContext` limit remains an upper bound.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MediaSizeLimits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_bytes: Option<u64>,
}

/// A provider/model-specific media limit entry accepted by both bindings.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProviderMediaLimits {
    pub provider: String,
    pub model: String,
    pub limits: MediaSizeLimits,
}

impl MediaSizeLimits {
    fn for_kind(self, kind: MediaKind) -> Option<u64> {
        match kind {
            MediaKind::Image => self.image_bytes,
            MediaKind::Audio => self.audio_bytes,
            MediaKind::Video => self.video_bytes,
            MediaKind::Document => self.document_bytes,
            MediaKind::Text | MediaKind::File => self.file_bytes,
        }
    }
}

impl PartialCapabilities {
    fn get(&self, modality: Modality) -> Option<CapabilityState> {
        match modality {
            Modality::Vision => self.vision,
            Modality::Pdf => self.pdf,
            Modality::AudioInput => self.audio_input,
            Modality::VideoInput => self.video_input,
            Modality::ToolResultImages => self.tool_result_images,
        }
    }
}

fn known_provider(provider: &str) -> PartialCapabilities {
    use CapabilityState::{Supported, Unsupported};
    match provider {
        "anthropic" => PartialCapabilities {
            vision: Some(Supported),
            pdf: Some(Supported),
            audio_input: Some(Unsupported),
            video_input: Some(Unsupported),
            tool_result_images: Some(Supported),
        },
        "google" | "gemini" => PartialCapabilities {
            vision: Some(Supported),
            pdf: Some(Supported),
            audio_input: Some(Supported),
            video_input: Some(Supported),
            tool_result_images: Some(Supported),
        },
        "openai" => PartialCapabilities {
            vision: Some(Supported),
            pdf: Some(Supported),
            audio_input: None,
            video_input: Some(Unsupported),
            tool_result_images: Some(Supported),
        },
        "cohere" => PartialCapabilities {
            vision: None,
            pdf: Some(Unsupported),
            audio_input: Some(Unsupported),
            video_input: Some(Unsupported),
            tool_result_images: Some(Unsupported),
        },
        _ => PartialCapabilities::default(),
    }
}

/// Resolve capabilities em camadas: override do consumidor, metadata por modelo,
/// perfil geral do provider e padrão conservador.
#[derive(Clone, Debug, Default)]
pub struct CapabilityResolver {
    overrides: BTreeMap<String, PartialCapabilities>,
    gateway: BTreeMap<String, PartialCapabilities>,
    media_limits: BTreeMap<String, MediaSizeLimits>,
}

fn model_key(provider: &str, model: &str) -> String {
    format!("{provider}:{model}")
}

impl CapabilityResolver {
    pub fn new() -> Self {
        Self::default()
    }

    /// Override do consumidor para `provider:model`.
    pub fn with_override(
        mut self,
        provider: &str,
        model: &str,
        capabilities: PartialCapabilities,
    ) -> Self {
        self.overrides
            .insert(model_key(provider, model), capabilities);
        self
    }

    /// Metadado de modalidades informado por um gateway para `provider:model`.
    pub fn with_gateway_metadata(
        mut self,
        provider: &str,
        model: &str,
        capabilities: PartialCapabilities,
    ) -> Self {
        self.gateway
            .insert(model_key(provider, model), capabilities);
        self
    }

    /// Adds per-modality byte ceilings for a provider/model pair.
    pub fn with_media_limits(
        mut self,
        provider: &str,
        model: &str,
        limits: MediaSizeLimits,
    ) -> Self {
        self.media_limits.insert(model_key(provider, model), limits);
        self
    }

    fn media_limit(&self, provider: &str, model: &str, kind: MediaKind) -> Option<u64> {
        self.media_limits
            .get(&model_key(provider, model))
            .copied()
            .and_then(|limits| limits.for_kind(kind))
    }

    /// Returns the configured per-modality ceilings for a provider/model pair.
    pub fn media_limits_for(&self, provider: &str, model: &str) -> MediaSizeLimits {
        MediaSizeLimits {
            image_bytes: self.media_limit(provider, model, MediaKind::Image),
            audio_bytes: self.media_limit(provider, model, MediaKind::Audio),
            video_bytes: self.media_limit(provider, model, MediaKind::Video),
            document_bytes: self.media_limit(provider, model, MediaKind::Document),
            file_bytes: self.media_limit(provider, model, MediaKind::File),
        }
    }

    pub fn resolve(&self, provider: &str, model: &str) -> ModalityCapabilities {
        let key = model_key(provider, model);
        let layers = [
            self.overrides.get(&key).copied().unwrap_or_default(),
            self.gateway.get(&key).copied().unwrap_or_default(),
            known_provider(provider),
        ];
        let pick = |modality: Modality| {
            layers
                .iter()
                .find_map(|layer| layer.get(modality))
                .unwrap_or(CapabilityState::Unknown)
        };
        ModalityCapabilities {
            vision: pick(Modality::Vision),
            pdf: pick(Modality::Pdf),
            audio_input: pick(Modality::AudioInput),
            video_input: pick(Modality::VideoInput),
            tool_result_images: pick(Modality::ToolResultImages),
        }
    }
}

// ---------------------------------------------------------------------------
// Store e preparação do conteúdo
// ---------------------------------------------------------------------------

/// Falhas ao ler um asset.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MediaError {
    #[error("asset indisponível")]
    Unavailable,
    #[error("mídia excede o limite configurado")]
    TooLarge,
    #[error("digest ou tamanho diverge do asset registrado")]
    Integrity,
    #[error("tipo de mídia não suportado pela operação")]
    UnsupportedType,
}

/// Store de mídia do consumidor. A autorização de acesso é dele: a Engine só
/// pede os bytes de uma referência que ele mesmo entregou.
#[async_trait]
pub trait MediaStore: Send + Sync {
    async fn read(&self, media_ref: &MediaRef) -> Result<Vec<u8>, MediaError>;

    /// Stores provider-generated bytes in the consumer's store. Read-only
    /// stores may keep the default implementation and reject this operation.
    async fn write_generated(
        &self,
        _bytes: Vec<u8>,
        _mime_type: &str,
        _name: &str,
    ) -> Result<MediaRef, MediaError> {
        Err(MediaError::UnsupportedType)
    }
}

/// Runtime-only media dependencies. This context is never serialized into a
/// chat request or persisted in conversation history.
#[derive(Clone)]
pub struct MediaExecutionContext {
    pub resolver: CapabilityResolver,
    pub store: Arc<dyn MediaStore>,
    pub max_media_bytes: u64,
    pub max_total_media_bytes: Option<u64>,
    pub max_media_parts: Option<usize>,
}

impl std::fmt::Debug for MediaExecutionContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaExecutionContext")
            .field("resolver", &self.resolver)
            .field("store", &"[consumer-owned]")
            .field("max_media_bytes", &self.max_media_bytes)
            .field("max_total_media_bytes", &self.max_total_media_bytes)
            .field("max_media_parts", &self.max_media_parts)
            .finish()
    }
}

impl MediaExecutionContext {
    pub fn new(resolver: CapabilityResolver, store: Arc<dyn MediaStore>) -> Self {
        Self {
            resolver,
            store,
            max_media_bytes: DEFAULT_MAX_MEDIA_BYTES,
            max_total_media_bytes: None,
            max_media_parts: None,
        }
    }

    /// Writes a generated image only through the consumer-owned media store,
    /// validating its signature, digest, size, and returned reference.
    pub async fn store_generated_image(
        &self,
        bytes: Vec<u8>,
        mime_type: &str,
        name: &str,
    ) -> Result<MediaRef, MediaError> {
        if bytes.is_empty() {
            return Err(MediaError::Integrity);
        }
        if bytes.len() as u64 > self.max_media_bytes {
            return Err(MediaError::TooLarge);
        }
        let detected = classify(&bytes, Some(mime_type));
        if detected.kind != MediaKind::Image || detected.mime_type != mime_type {
            return Err(MediaError::UnsupportedType);
        }
        let expected = MediaRef {
            asset_id: String::new(),
            sha256: sha256_hex(&bytes),
            mime_type: detected.mime_type,
            size_bytes: bytes.len() as u64,
            name: name.to_owned(),
        };
        let stored = self
            .store
            .write_generated(bytes, &expected.mime_type, name)
            .await?;
        if stored.asset_id.trim().is_empty()
            || stored.sha256 != expected.sha256
            || stored.mime_type != expected.mime_type
            || stored.size_bytes != expected.size_bytes
            || stored.name != expected.name
        {
            return Err(MediaError::Integrity);
        }
        Ok(stored)
    }

    pub fn with_max_media_bytes(mut self, max_media_bytes: u64) -> Self {
        self.max_media_bytes = max_media_bytes;
        self
    }

    /// Caps the sum of media bytes the context may materialize for one request.
    pub fn with_max_total_media_bytes(mut self, limit: u64) -> Self {
        self.max_total_media_bytes = Some(limit);
        self
    }

    /// Caps the number of media assets the context may materialize for one request.
    pub fn with_max_media_parts(mut self, limit: usize) -> Self {
        self.max_media_parts = Some(limit);
        self
    }

    /// Materializes one consumer-owned audio/video asset for an operation
    /// such as batch transcription, enforcing the same integrity and budgets
    /// used by multimodal chat.
    #[doc(hidden)]
    pub async fn materialize_transcription_asset(
        &self,
        media_ref: &MediaRef,
    ) -> Result<MaterializedMedia, MediaError> {
        if media_ref.size_bytes == 0 || media_ref.size_bytes > self.max_media_bytes {
            return Err(MediaError::TooLarge);
        }
        let mut budget = MediaBudget::new(self.max_total_media_bytes, self.max_media_parts);
        budget
            .reserve(media_ref.size_bytes)
            .map_err(|_| MediaError::TooLarge)?;
        let data = read_verified(media_ref, self.store.as_ref(), self.max_media_bytes)
            .await
            .map_err(|error| {
                if error.starts_with("mídia excede") {
                    MediaError::TooLarge
                } else if error.contains("divergente") {
                    MediaError::Integrity
                } else {
                    MediaError::Unavailable
                }
            })?;
        let detected = classify(&data, Some(&media_ref.mime_type));
        if !matches!(detected.kind, MediaKind::Audio | MediaKind::Video) {
            return Err(MediaError::UnsupportedType);
        }
        Ok(MaterializedMedia {
            kind: detected.kind,
            mime_type: detected.mime_type,
            name: media_ref.name.clone(),
            bytes: data,
        })
    }

    /// Prepares standalone content using the same limits and resolver as chat.
    pub async fn prepare_content(
        &self,
        provider: &str,
        model: &str,
        parts: Vec<ContentPart>,
        site: ContentSite,
    ) -> PreparedContent {
        self.prepare_contents(provider, model, vec![parts], site)
            .await
            .pop()
            .expect("one content batch returns one prepared result")
    }

    /// Prepares multiple operation inputs against one shared request budget.
    pub async fn prepare_contents(
        &self,
        provider: &str,
        model: &str,
        contents: Vec<Vec<ContentPart>>,
        site: ContentSite,
    ) -> Vec<PreparedContent> {
        self.prepare_contents_with_max_media_bytes(
            provider,
            model,
            contents,
            site,
            self.max_media_bytes,
        )
        .await
    }

    /// Prepares multiple inputs with one shared budget and an additional
    /// operation-specific per-asset ceiling.
    pub async fn prepare_contents_with_max_media_bytes(
        &self,
        provider: &str,
        model: &str,
        contents: Vec<Vec<ContentPart>>,
        site: ContentSite,
        max_media_bytes: u64,
    ) -> Vec<PreparedContent> {
        let capabilities = self.resolver.resolve(provider, model);
        self.prepare_contents_with_capabilities(
            provider,
            model,
            contents,
            site,
            max_media_bytes,
            capabilities,
        )
        .await
    }

    /// Prepares multiple inputs using discovered operation capabilities and
    /// one shared request budget.
    pub async fn prepare_contents_with_capabilities(
        &self,
        provider: &str,
        model: &str,
        contents: Vec<Vec<ContentPart>>,
        site: ContentSite,
        max_media_bytes: u64,
        capabilities: ModalityCapabilities,
    ) -> Vec<PreparedContent> {
        let mut budget = MediaBudget::new(self.max_total_media_bytes, self.max_media_parts);
        let model_limits = self.resolver.media_limits_for(provider, model);
        let mut prepared = Vec::with_capacity(contents.len());
        for parts in contents {
            prepared.push(
                prepare_content_with_budget(
                    parts,
                    MediaPreparation {
                        capabilities: &capabilities,
                        store: self.store.as_ref(),
                        model,
                        site,
                        max_media_bytes: self.max_media_bytes.min(max_media_bytes),
                        model_limits,
                    },
                    &mut budget,
                )
                .await,
            );
        }
        prepared
    }

    /// Prepares media in the current user turn and following tool results.
    pub async fn prepare_request(
        &self,
        provider: &str,
        request: crate::types::ChatRequest,
    ) -> PreparedRequest {
        let capabilities = self.resolver.resolve(provider, &request.model);
        self.prepare_request_with_capabilities(provider, request, capabilities)
            .await
    }

    /// Prepares the request as text/reference only after a provider specifically
    /// rejects a multimodal payload. This is a single retry path, not a default.
    pub async fn prepare_request_text_fallback(
        &self,
        provider: &str,
        request: crate::types::ChatRequest,
    ) -> PreparedRequest {
        let unsupported = CapabilityState::Unsupported;
        self.prepare_request_with_capabilities(
            provider,
            request,
            ModalityCapabilities {
                vision: unsupported,
                pdf: unsupported,
                audio_input: unsupported,
                video_input: unsupported,
                tool_result_images: unsupported,
            },
        )
        .await
    }

    async fn prepare_request_with_capabilities(
        &self,
        provider: &str,
        mut request: crate::types::ChatRequest,
        capabilities: ModalityCapabilities,
    ) -> PreparedRequest {
        let start = request
            .messages
            .iter()
            .rposition(|message| message.role == crate::types::MessageRole::User)
            .unwrap_or(request.messages.len());
        let mut decisions = Vec::new();
        let mut budget = MediaBudget::new(self.max_total_media_bytes, self.max_media_parts);
        for (message_index, message) in request.messages.iter_mut().enumerate().skip(start) {
            if !matches!(
                message.role,
                crate::types::MessageRole::User | crate::types::MessageRole::Tool
            ) {
                continue;
            }
            let site = if message.role == crate::types::MessageRole::Tool {
                ContentSite::ToolResult
            } else {
                ContentSite::UserMessage
            };
            let crate::types::MessageContent::Parts(parts) = &mut message.content else {
                continue;
            };
            let prepared = prepare_content_with_budget(
                std::mem::take(parts),
                MediaPreparation {
                    capabilities: &capabilities,
                    store: self.store.as_ref(),
                    model: &request.model,
                    site,
                    max_media_bytes: self.max_media_bytes,
                    model_limits: self.resolver.media_limits_for(provider, &request.model),
                },
                &mut budget,
            )
            .await;
            *parts = prepared.parts;
            decisions.extend(prepared.decisions.into_iter().map(|mut decision| {
                decision.message_index = message_index;
                decision
            }));
        }
        PreparedRequest {
            request: crate::types::EphemeralChatRequest::new(request),
            decisions,
        }
    }
}

/// A prepared request and redacted routing evidence for its media parts.
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedRequest {
    pub request: crate::types::EphemeralChatRequest,
    pub decisions: Vec<MediaDecision>,
}

/// Como uma parte de mídia segue ao modelo.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MediaMode {
    Native,
    Image,
    Text,
    Reference,
}

/// Registro da decisão tomada para uma parte; não contém o conteúdo.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MediaDecision {
    /// Index in `ChatRequest.messages`; zero for standalone `prepare_content`.
    pub message_index: usize,
    pub part_index: usize,
    pub name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub mode: MediaMode,
    pub reason: String,
    pub model: String,
}

#[doc(hidden)]
pub fn has_native_media(decisions: &[MediaDecision]) -> bool {
    decisions
        .iter()
        .any(|decision| matches!(decision.mode, MediaMode::Native | MediaMode::Image))
}

#[doc(hidden)]
pub fn mark_text_retry(decisions: &mut [MediaDecision]) {
    for decision in decisions {
        decision.reason = "provider rejeitou mídia; única nova tentativa em texto".to_owned();
    }
}

/// Conteúdo pronto para o provider e as decisões que o produziram.
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedContent {
    pub parts: Vec<ContentPart>,
    pub decisions: Vec<MediaDecision>,
}

/// Onde a parte aparece; resultado de tool exige `tool_result_images` para
/// enviar imagem nativa.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentSite {
    UserMessage,
    ToolResult,
}

/// Prepara as partes de uma mensagem para um modelo.
///
/// Partes que não são mídia passam sem mudança. Cada parte de mídia é
/// reidratada (digest e tamanho conferidos), e vira nativa, imagens, texto ou
/// referência conforme as capabilities. Asset ausente ou adulterado nunca é
/// erro: a parte vira uma nota e o motivo fica na decisão.
pub async fn prepare_content(
    parts: Vec<ContentPart>,
    capabilities: &ModalityCapabilities,
    store: &dyn MediaStore,
    model: &str,
    site: ContentSite,
) -> PreparedContent {
    prepare_content_with_limit(parts, capabilities, store, model, site, u64::MAX).await
}

/// Prepare media while refusing to read assets that exceed a byte limit.
pub async fn prepare_content_with_limit(
    parts: Vec<ContentPart>,
    capabilities: &ModalityCapabilities,
    store: &dyn MediaStore,
    model: &str,
    site: ContentSite,
    max_media_bytes: u64,
) -> PreparedContent {
    prepare_content_with_limits(
        parts,
        capabilities,
        store,
        model,
        site,
        max_media_bytes,
        MediaSizeLimits::default(),
    )
    .await
}

/// Prepare media with both a global ceiling and optional modality-specific
/// ceilings. The lower configured ceiling applies to each asset.
pub async fn prepare_content_with_limits(
    parts: Vec<ContentPart>,
    capabilities: &ModalityCapabilities,
    store: &dyn MediaStore,
    model: &str,
    site: ContentSite,
    max_media_bytes: u64,
    model_limits: MediaSizeLimits,
) -> PreparedContent {
    let mut budget = MediaBudget::default();
    prepare_content_with_budget(
        parts,
        MediaPreparation {
            capabilities,
            store,
            model,
            site,
            max_media_bytes,
            model_limits,
        },
        &mut budget,
    )
    .await
}

struct MediaPreparation<'a> {
    capabilities: &'a ModalityCapabilities,
    store: &'a dyn MediaStore,
    model: &'a str,
    site: ContentSite,
    max_media_bytes: u64,
    model_limits: MediaSizeLimits,
}

#[derive(Clone, Debug, Default)]
struct MediaBudget {
    max_total_media_bytes: Option<u64>,
    max_media_parts: Option<usize>,
    total_media_bytes: u64,
    media_parts: usize,
}

impl MediaBudget {
    fn new(max_total_media_bytes: Option<u64>, max_media_parts: Option<usize>) -> Self {
        Self {
            max_total_media_bytes,
            max_media_parts,
            ..Self::default()
        }
    }

    fn reserve(&mut self, size_bytes: u64) -> Result<(), &'static str> {
        if self
            .max_media_parts
            .is_some_and(|limit| self.media_parts >= limit)
        {
            return Err("mídia excede o limite agregado de assets");
        }
        let next_count = self
            .media_parts
            .checked_add(1)
            .ok_or("mídia excede o limite agregado de assets")?;
        let next_total = self
            .total_media_bytes
            .checked_add(size_bytes)
            .ok_or("mídia excede o limite agregado de bytes")?;
        if self
            .max_total_media_bytes
            .is_some_and(|limit| next_total > limit)
        {
            return Err("mídia excede o limite agregado de bytes");
        }
        self.media_parts = next_count;
        self.total_media_bytes = next_total;
        Ok(())
    }
}

async fn prepare_content_with_budget(
    parts: Vec<ContentPart>,
    preparation: MediaPreparation<'_>,
    budget: &mut MediaBudget,
) -> PreparedContent {
    let mut prepared = Vec::with_capacity(parts.len());
    let mut decisions = Vec::new();
    for (index, part) in parts.into_iter().enumerate() {
        let Some((kind, media)) = media_of(&part) else {
            prepared.push(part);
            continue;
        };
        let limit = preparation
            .model_limits
            .for_kind(kind)
            .map_or(preparation.max_media_bytes, |specific| {
                preparation.max_media_bytes.min(specific)
            });
        let image_limit = preparation
            .model_limits
            .image_bytes
            .map_or(preparation.max_media_bytes, |specific| {
                preparation.max_media_bytes.min(specific)
            });
        let outcome = decide(kind, media, &preparation, limit, image_limit, budget).await;
        decisions.push(MediaDecision {
            message_index: 0,
            part_index: index,
            name: media.media_ref.name.clone(),
            mime_type: outcome
                .mime_type
                .clone()
                .unwrap_or_else(|| media.media_ref.mime_type.clone()),
            size_bytes: media.media_ref.size_bytes,
            sha256: media.media_ref.sha256.clone(),
            mode: outcome.mode,
            reason: outcome.reason,
            model: preparation.model.to_owned(),
        });
        prepared.extend(outcome.parts);
    }
    PreparedContent {
        parts: prepared,
        decisions,
    }
}

fn media_of(part: &ContentPart) -> Option<(MediaKind, &MediaPart)> {
    match part {
        ContentPart::Image(media) => Some((MediaKind::Image, media)),
        ContentPart::Audio(media) => Some((MediaKind::Audio, media)),
        ContentPart::Video(media) => Some((MediaKind::Video, media)),
        ContentPart::Document(media) => Some((MediaKind::Document, media)),
        ContentPart::File(media) => Some((MediaKind::File, media)),
        _ => None,
    }
}

struct Outcome {
    mode: MediaMode,
    reason: String,
    parts: Vec<ContentPart>,
    mime_type: Option<String>,
}

fn text_part(text: String) -> ContentPart {
    ContentPart::Text { text }
}

async fn read_verified(
    media_ref: &MediaRef,
    store: &dyn MediaStore,
    max_media_bytes: u64,
) -> Result<Vec<u8>, String> {
    if media_ref.size_bytes > max_media_bytes {
        return Err("mídia excede o limite configurado".to_owned());
    }
    let data = store
        .read(media_ref)
        .await
        .map_err(|_| "asset indisponível".to_owned())?;
    if data.len() as u64 > max_media_bytes {
        return Err("mídia excede o limite configurado".to_owned());
    }
    if data.len() as u64 != media_ref.size_bytes {
        return Err("tamanho divergente do registrado".to_owned());
    }
    if sha256_hex(&data) != media_ref.sha256 {
        return Err("digest divergente do registrado".to_owned());
    }
    Ok(data)
}

async fn read_verified_with_budget(
    media_ref: &MediaRef,
    store: &dyn MediaStore,
    max_media_bytes: u64,
    budget: &mut MediaBudget,
) -> Result<Vec<u8>, String> {
    if media_ref.size_bytes > max_media_bytes {
        return Err("mídia excede o limite configurado".to_owned());
    }
    budget
        .reserve(media_ref.size_bytes)
        .map_err(str::to_owned)?;
    read_verified(media_ref, store, max_media_bytes).await
}

fn is_media_limit_error(error: &str) -> bool {
    error.starts_with("mídia excede o limite")
}

fn fallback(kind: MediaKind, media: &MediaPart, reason: &str) -> Outcome {
    let has_text = media
        .text
        .as_deref()
        .is_some_and(|text| !text.trim().is_empty());
    Outcome {
        mode: if has_text {
            MediaMode::Text
        } else {
            MediaMode::Reference
        },
        reason: reason.to_owned(),
        parts: vec![text_part(media.textual_form(kind))],
        mime_type: None,
    }
}

fn unavailable(media: &MediaPart, why: &str) -> Outcome {
    Outcome {
        mode: MediaMode::Reference,
        reason: why.to_owned(),
        parts: vec![text_part(format!(
            "[anexo não enviado: {}]",
            media.media_ref.name
        ))],
        mime_type: None,
    }
}

fn inline(kind: MediaKind, mime_type: &str, media_ref: &MediaRef, data: &[u8]) -> InlineMedia {
    InlineMedia {
        kind,
        mime_type: mime_type.to_owned(),
        name: media_ref.name.clone(),
        data_base64: STANDARD.encode(data),
    }
}

async fn decide(
    kind: MediaKind,
    media: &MediaPart,
    preparation: &MediaPreparation<'_>,
    max_media_bytes: u64,
    max_image_bytes: u64,
    budget: &mut MediaBudget,
) -> Outcome {
    let capabilities = preparation.capabilities;
    let store = preparation.store;
    let site = preparation.site;
    let vision = capabilities.vision.is_supported();
    let native = match kind {
        MediaKind::Image => {
            vision
                && (site == ContentSite::UserMessage
                    || capabilities.tool_result_images.is_supported())
        }
        MediaKind::Audio => capabilities.audio_input.is_supported(),
        MediaKind::Video => capabilities.video_input.is_supported(),
        MediaKind::Document => capabilities.pdf.is_supported(),
        MediaKind::Text | MediaKind::File => false,
    };

    if native {
        return match read_verified_with_budget(&media.media_ref, store, max_media_bytes, budget)
            .await
        {
            Ok(data) => {
                let detected = classify(&data, Some(&media.media_ref.mime_type));
                if detected.kind != kind {
                    return fallback(
                        kind,
                        media,
                        "tipo detectado nos bytes diverge do tipo declarado",
                    );
                }
                if kind == MediaKind::Document && detected.mime_type != "application/pdf" {
                    return fallback(
                        kind,
                        media,
                        "o provider aceita PDF, mas os bytes identificam outro documento",
                    );
                }
                let declared_mime = media
                    .media_ref
                    .mime_type
                    .split(';')
                    .next()
                    .unwrap_or(&media.media_ref.mime_type)
                    .trim();
                let mime_changed = declared_mime != detected.mime_type;
                let item = inline(kind, &detected.mime_type, &media.media_ref, &data);
                let part = if kind == MediaKind::Image {
                    ContentPart::ImageUrl {
                        image_url: ImageUrl {
                            url: item.data_url(),
                            detail: None,
                        },
                    }
                } else {
                    ContentPart::Inline(item)
                };
                Outcome {
                    mode: MediaMode::Native,
                    reason: if mime_changed {
                        "MIME declarado diverge; corrigido pela assinatura dos bytes".to_owned()
                    } else {
                        "o modelo declara a modalidade".to_owned()
                    },
                    parts: vec![part],
                    mime_type: Some(detected.mime_type),
                }
            }
            Err(why) if is_media_limit_error(&why) => fallback(kind, media, &why),
            Err(why) => unavailable(media, &why),
        };
    }

    let derives_images = matches!(kind, MediaKind::Document | MediaKind::Video)
        && vision
        && !media.previews.is_empty()
        && (site == ContentSite::UserMessage || capabilities.tool_result_images.is_supported());
    if derives_images {
        let mut parts = vec![text_part(media.textual_form(kind))];
        for preview in &media.previews {
            match read_verified_with_budget(preview, store, max_image_bytes, budget).await {
                Ok(data) => {
                    let detected = classify(&data, Some(&preview.mime_type));
                    if detected.kind != MediaKind::Image {
                        return fallback(
                            kind,
                            media,
                            "preview não contém uma imagem reconhecida pelos bytes",
                        );
                    }
                    parts.push(ContentPart::ImageUrl {
                        image_url: ImageUrl {
                            url: inline(MediaKind::Image, &detected.mime_type, preview, &data)
                                .data_url(),
                            detail: None,
                        },
                    });
                }
                Err(why) if is_media_limit_error(&why) => {
                    return fallback(kind, media, &why);
                }
                Err(why) => return unavailable(media, &why),
            }
        }
        return Outcome {
            mode: MediaMode::Image,
            reason: "o modelo lê imagem, não o arquivo".to_owned(),
            parts,
            mime_type: None,
        };
    }

    let reason = match kind {
        MediaKind::Text | MediaKind::File => "arquivo sem forma nativa",
        _ => "o modelo não declara a modalidade",
    };
    fallback(kind, media, reason)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n0000000000000000";
    const PDF: &[u8] = b"%PDF-1.4\n1 0 obj\n<<>>\nendobj\n";

    #[derive(Default)]
    struct MemoryStore(HashMap<String, Vec<u8>>);

    impl MemoryStore {
        fn put(&mut self, id: &str, data: &[u8]) -> MediaRef {
            self.0.insert(id.to_owned(), data.to_vec());
            reference(id, data, "x")
        }
    }

    #[async_trait]
    impl MediaStore for MemoryStore {
        async fn read(&self, media_ref: &MediaRef) -> Result<Vec<u8>, MediaError> {
            self.0
                .get(&media_ref.asset_id)
                .cloned()
                .ok_or(MediaError::Unavailable)
        }
    }

    fn reference(id: &str, data: &[u8], name: &str) -> MediaRef {
        MediaRef {
            asset_id: id.to_owned(),
            sha256: sha256_hex(data),
            mime_type: classify(data, None).mime_type,
            size_bytes: data.len() as u64,
            name: name.to_owned(),
        }
    }

    fn part(media_ref: MediaRef, text: Option<&str>, previews: Vec<MediaRef>) -> MediaPart {
        MediaPart {
            media_ref,
            text: text.map(str::to_owned),
            previews,
        }
    }

    fn caps(vision: bool, pdf: bool) -> ModalityCapabilities {
        let state = |on| {
            if on {
                CapabilityState::Supported
            } else {
                CapabilityState::Unsupported
            }
        };
        ModalityCapabilities {
            vision: state(vision),
            pdf: state(pdf),
            audio_input: CapabilityState::Unsupported,
            video_input: CapabilityState::Unsupported,
            tool_result_images: state(vision),
        }
    }

    #[tokio::test]
    async fn shared_media_contract_checks_digest() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/media-v1.json")).unwrap();
        let data = STANDARD
            .decode(fixture["asset_base64"].as_str().unwrap())
            .unwrap();
        let mut store = MemoryStore::default();
        store.0.insert("asset-pdf".into(), data);
        for case in fixture["cases"].as_array().unwrap() {
            let part: ContentPart = serde_json::from_value(case["part"].clone()).unwrap();
            let prepared = prepare_content(
                vec![part],
                &caps(true, true),
                &store,
                "fixture-model",
                ContentSite::UserMessage,
            )
            .await;
            assert_eq!(
                serde_json::to_value(prepared.decisions[0].mode).unwrap(),
                case["mode"]
            );
        }
    }

    #[test]
    fn classifica_pelos_bytes_e_nao_pelo_mime_declarado() {
        assert_eq!(classify(PNG, Some("text/plain")).kind, MediaKind::Image);
        assert_eq!(classify(PNG, None).mime_type, "image/png");
        assert_eq!(
            classify(PDF, Some("image/png")),
            classified(MediaKind::Document, "application/pdf")
        );
        assert_eq!(
            classify(b"\xFF\xD8\xFF\xE0abcd", None).mime_type,
            "image/jpeg"
        );
        assert_eq!(classify(b"GIF89a....", None).kind, MediaKind::Image);
        assert_eq!(
            classify(b"RIFF\0\0\0\0WEBPVP8 ", None).mime_type,
            "image/webp"
        );
        assert_eq!(
            classify(b"RIFF\0\0\0\0WAVEfmt ", None).kind,
            MediaKind::Audio
        );
        assert_eq!(classify(b"fLaC....", None).mime_type, "audio/flac");
        assert_eq!(classify(b"OggS....", None).mime_type, "audio/ogg");
        assert_eq!(
            classify(b"\0\0\0\x18ftypisom....", None).mime_type,
            "video/mp4"
        );
        assert_eq!(
            classify(b"\0\0\0\x18ftypM4A ....", None).kind,
            MediaKind::Audio
        );
        assert_eq!(
            classify(b"\x1A\x45\xDF\xA3....", None).kind,
            MediaKind::Video
        );
    }

    #[test]
    fn classifica_office_odf_zip_texto_e_binario() {
        let docx = b"PK\x03\x04\0\0\0\0word/document.xml";
        assert_eq!(classify(docx, None).kind, MediaKind::Document);
        assert!(classify(docx, None).mime_type.contains("wordprocessingml"));
        let xlsx = b"PK\x03\x04\0\0\0\0xl/workbook.xml";
        assert!(classify(xlsx, None).mime_type.contains("spreadsheetml"));
        let odt = b"PK\x03\x04\0\0\0\0mimetypeapplication/vnd.oasis.opendocument.text";
        assert_eq!(
            classify(odt, None).mime_type,
            "application/vnd.oasis.opendocument.text"
        );
        assert_eq!(
            classify(b"PK\x03\x04\0\0\0\0outro.txt", None),
            classified(MediaKind::File, "application/zip")
        );
        assert_eq!(
            classify(
                "olá, mundo".as_bytes(),
                Some("text/markdown; charset=utf-8")
            ),
            classified(MediaKind::Text, "text/markdown")
        );
        assert_eq!(classify(b"abc", Some("image/png")).mime_type, "text/plain");
        assert_eq!(
            classify(&[0, 159, 146, 150, 1, 2, 3], None),
            classified(MediaKind::File, "application/octet-stream")
        );
    }

    #[test]
    fn digest_sha256_conhecido() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn resolver_respeita_a_ordem_das_camadas() {
        let resolver = CapabilityResolver::new()
            .with_gateway_metadata(
                "openrouter",
                "m",
                PartialCapabilities {
                    vision: Some(CapabilityState::Supported),
                    pdf: Some(CapabilityState::Supported),
                    ..PartialCapabilities::default()
                },
            )
            .with_override(
                "openrouter",
                "m",
                PartialCapabilities {
                    pdf: Some(CapabilityState::Unsupported),
                    ..PartialCapabilities::default()
                },
            );
        let resolved = resolver.resolve("openrouter", "m");
        assert_eq!(resolved.vision, CapabilityState::Supported);
        assert_eq!(resolved.pdf, CapabilityState::Unsupported, "override vence");
        assert_eq!(resolved.audio_input, CapabilityState::Unknown);
    }

    #[test]
    fn metadata_do_modelo_vence_perfil_generico_do_provider() {
        let resolver = CapabilityResolver::new().with_gateway_metadata(
            "openai",
            "text-only-model",
            PartialCapabilities {
                vision: Some(CapabilityState::Unsupported),
                pdf: Some(CapabilityState::Unsupported),
                ..PartialCapabilities::default()
            },
        );
        let resolved = resolver.resolve("openai", "text-only-model");
        assert_eq!(resolved.vision, CapabilityState::Unsupported);
        assert_eq!(resolved.pdf, CapabilityState::Unsupported);
        assert_eq!(resolved.audio_input, CapabilityState::Unknown);
        assert_eq!(
            CapabilityResolver::new().resolve("anthropic", "claude").pdf,
            CapabilityState::Supported,
            "provider profile remains the fallback when model metadata is absent"
        );
        assert_eq!(
            CapabilityResolver::new().resolve("desconhecido", "x"),
            ModalityCapabilities::UNKNOWN
        );
    }

    #[test]
    fn openai_chat_completions_declara_pdf_nativo() {
        let capabilities = CapabilityResolver::new().resolve("openai", "model-x");
        assert_eq!(capabilities.pdf, CapabilityState::Supported);
        assert_eq!(capabilities.audio_input, CapabilityState::Unknown);
    }

    #[test]
    fn openai_profiles_keep_audio_unknown_without_model_metadata() {
        let capabilities = CapabilityResolver::new().resolve("openai_responses", "model-x");
        assert_eq!(capabilities.audio_input, CapabilityState::Unknown);
        let chat = CapabilityResolver::new().resolve("openai", "model-x");
        assert_eq!(chat.audio_input, CapabilityState::Unknown);
    }

    #[tokio::test]
    async fn imagem_nativa_vira_data_url_e_registra_a_decisao() {
        let mut store = MemoryStore::default();
        let media = part(store.put("a", PNG), None, vec![]);
        let result = prepare_content(
            vec![text_part("olhe".into()), ContentPart::Image(media)],
            &caps(true, false),
            &store,
            "modelo",
            ContentSite::UserMessage,
        )
        .await;
        assert_eq!(result.parts.len(), 2);
        match &result.parts[1] {
            ContentPart::ImageUrl { image_url } => {
                assert!(image_url.url.starts_with("data:image/png;base64,"));
            }
            other => panic!("esperava imagem, veio {other:?}"),
        }
        assert_eq!(result.decisions.len(), 1);
        assert_eq!(result.decisions[0].mode, MediaMode::Native);
        assert_eq!(result.decisions[0].part_index, 1);
        assert_eq!(result.decisions[0].model, "modelo");
    }

    #[tokio::test]
    async fn mime_da_imagem_nativa_e_corrigido_pela_assinatura_dos_bytes() {
        let mut store = MemoryStore::default();
        let mut media = part(store.put("a", PNG), None, vec![]);
        media.media_ref.mime_type = "image/jpeg".into();
        let result = prepare_content(
            vec![ContentPart::Image(media)],
            &caps(true, false),
            &store,
            "modelo",
            ContentSite::UserMessage,
        )
        .await;

        assert!(matches!(
            &result.parts[0],
            ContentPart::ImageUrl { image_url } if image_url.url.starts_with("data:image/png;base64,")
        ));
        assert_eq!(result.decisions[0].mime_type, "image/png");
        assert!(
            result.decisions[0]
                .reason
                .contains("MIME declarado diverge")
        );
    }

    #[tokio::test]
    async fn tipo_declarado_divergente_nao_envia_bytes_como_outra_modalidade() {
        let mut store = MemoryStore::default();
        let media = part(store.put("a", PDF), Some("[imagem: arquivo]"), vec![]);
        let result = prepare_content(
            vec![ContentPart::Image(media)],
            &caps(true, true),
            &store,
            "modelo",
            ContentSite::UserMessage,
        )
        .await;

        assert_eq!(result.decisions[0].mode, MediaMode::Text);
        assert!(
            result.decisions[0]
                .reason
                .contains("tipo detectado nos bytes")
        );
        assert!(matches!(&result.parts[0], ContentPart::Text { text } if text.contains("imagem")));
    }

    #[tokio::test]
    async fn pdf_nativo_usa_mime_detectado_mesmo_com_declaracao_generica() {
        let mut store = MemoryStore::default();
        let mut media = part(store.put("pdf", PDF), None, vec![]);
        media.media_ref.mime_type = "application/octet-stream".into();
        let result = prepare_content(
            vec![ContentPart::Document(media)],
            &caps(true, true),
            &store,
            "modelo",
            ContentSite::UserMessage,
        )
        .await;

        assert_eq!(result.decisions[0].mode, MediaMode::Native);
        assert_eq!(result.decisions[0].mime_type, "application/pdf");
        assert!(matches!(
            &result.parts[0],
            ContentPart::Inline(item) if item.mime_type == "application/pdf"
        ));
    }

    #[tokio::test]
    async fn imagem_sem_visao_cai_na_forma_textual_ou_na_referencia() {
        let mut store = MemoryStore::default();
        let com_texto = part(store.put("a", PNG), Some("[imagem: gato]"), vec![]);
        let sem_texto = part(reference("b", PNG, "foto.png"), None, vec![]);
        let result = prepare_content(
            vec![ContentPart::Image(com_texto), ContentPart::Image(sem_texto)],
            &caps(false, false),
            &store,
            "m",
            ContentSite::UserMessage,
        )
        .await;
        assert_eq!(result.decisions[0].mode, MediaMode::Text);
        assert_eq!(result.decisions[1].mode, MediaMode::Reference);
        assert!(
            matches!(&result.parts[1], ContentPart::Text { text } if text.contains("foto.png"))
        );
    }

    #[tokio::test]
    async fn imagem_de_resultado_de_tool_exige_a_capability_propria() {
        let mut store = MemoryStore::default();
        let media = part(store.put("a", PNG), None, vec![]);
        let mut capabilities = caps(true, false);
        capabilities.tool_result_images = CapabilityState::Unsupported;
        let result = prepare_content(
            vec![ContentPart::Image(media)],
            &capabilities,
            &store,
            "m",
            ContentSite::ToolResult,
        )
        .await;
        assert_eq!(result.decisions[0].mode, MediaMode::Reference);
    }

    #[tokio::test]
    async fn pdf_nativo_so_quando_o_modelo_le_pdf() {
        let mut store = MemoryStore::default();
        let media = part(store.put("p", PDF), Some("texto extraído"), vec![]);
        let nativo = prepare_content(
            vec![ContentPart::Document(media.clone())],
            &caps(true, true),
            &store,
            "m",
            ContentSite::UserMessage,
        )
        .await;
        assert_eq!(nativo.decisions[0].mode, MediaMode::Native);
        assert!(
            matches!(&nativo.parts[0], ContentPart::Inline(item) if item.mime_type == "application/pdf")
        );

        let texto = prepare_content(
            vec![ContentPart::Document(media)],
            &caps(false, false),
            &store,
            "m",
            ContentSite::UserMessage,
        )
        .await;
        assert_eq!(texto.decisions[0].mode, MediaMode::Text);
        assert!(matches!(&texto.parts[0], ContentPart::Text { text } if text == "texto extraído"));
    }

    #[tokio::test]
    async fn pdf_vira_imagens_quando_o_modelo_so_le_imagem() {
        let mut store = MemoryStore::default();
        let page = store.put("pg1", PNG);
        let media = part(store.put("p", PDF), Some("[documento: a.pdf]"), vec![page]);
        let result = prepare_content(
            vec![ContentPart::Document(media)],
            &caps(true, false),
            &store,
            "m",
            ContentSite::UserMessage,
        )
        .await;
        assert_eq!(result.decisions[0].mode, MediaMode::Image);
        assert_eq!(result.parts.len(), 2);
        assert!(matches!(result.parts[1], ContentPart::ImageUrl { .. }));
    }

    #[tokio::test]
    async fn preview_que_nao_e_imagem_nao_e_enviado_como_imagem() {
        let mut store = MemoryStore::default();
        let preview = store.put("preview", PDF);
        let media = part(
            store.put("document", PDF),
            Some("texto extraído"),
            vec![preview],
        );
        let result = prepare_content(
            vec![ContentPart::Document(media)],
            &caps(true, false),
            &store,
            "modelo",
            ContentSite::UserMessage,
        )
        .await;

        assert_eq!(result.decisions[0].mode, MediaMode::Text);
        assert!(
            result.decisions[0]
                .reason
                .contains("preview não contém uma imagem")
        );
        assert!(
            result
                .parts
                .iter()
                .all(|part| !matches!(part, ContentPart::ImageUrl { .. }))
        );
    }

    #[tokio::test]
    async fn digest_adulterado_ou_asset_ausente_vira_nota_com_motivo() {
        let mut store = MemoryStore::default();
        let mut media = part(store.put("a", PNG), None, vec![]);
        media.media_ref.sha256 = sha256_hex(b"outro conteudo");
        let adulterado = prepare_content(
            vec![ContentPart::Image(media)],
            &caps(true, false),
            &store,
            "m",
            ContentSite::UserMessage,
        )
        .await;
        assert_eq!(adulterado.decisions[0].mode, MediaMode::Reference);
        assert!(adulterado.decisions[0].reason.contains("digest"));
        assert!(
            matches!(&adulterado.parts[0], ContentPart::Text { text } if text.contains("não enviado"))
        );

        let ausente = prepare_content(
            vec![ContentPart::Image(part(
                reference("nao-existe", PNG, "x.png"),
                None,
                vec![],
            ))],
            &caps(true, false),
            &store,
            "m",
            ContentSite::UserMessage,
        )
        .await;
        assert!(ausente.decisions[0].reason.contains("indisponível"));
    }

    #[tokio::test]
    async fn arquivo_generico_nunca_vai_nativo() {
        let store = MemoryStore::default();
        let media = part(
            reference("z", b"PK\x03\x04\0\0\0\0outro", "dados.zip"),
            None,
            vec![],
        );
        let result = prepare_content(
            vec![ContentPart::File(media)],
            &caps(true, true),
            &store,
            "m",
            ContentSite::UserMessage,
        )
        .await;
        assert_eq!(result.decisions[0].mode, MediaMode::Reference);
        assert!(
            matches!(&result.parts[0], ContentPart::Text { text } if text.contains("dados.zip"))
        );
    }

    #[tokio::test]
    async fn size_limit_is_checked_before_reading_media() {
        let mut store = MemoryStore::default();
        let media = part(store.put("large", PDF), Some("extracted text"), vec![]);
        let result = prepare_content_with_limit(
            vec![ContentPart::Document(media)],
            &caps(true, true),
            &store,
            "m",
            ContentSite::UserMessage,
            4,
        )
        .await;

        assert_eq!(result.decisions[0].mode, MediaMode::Text);
        assert!(result.decisions[0].reason.contains("limite"));
        assert!(matches!(&result.parts[0], ContentPart::Text { text } if text == "extracted text"));
    }

    #[tokio::test]
    async fn media_context_limits_total_bytes_and_asset_count() {
        let mut store = MemoryStore::default();
        let first = ContentPart::Image(part(store.put("first", PNG), None, vec![]));
        let second = ContentPart::Image(part(store.put("second", PNG), None, vec![]));
        let context = MediaExecutionContext::new(CapabilityResolver::new(), Arc::new(store))
            .with_max_total_media_bytes(PNG.len() as u64);

        let prepared = context
            .prepare_content(
                "openai",
                "model",
                vec![first.clone(), second.clone()],
                ContentSite::UserMessage,
            )
            .await;
        assert_eq!(prepared.decisions[0].mode, MediaMode::Native);
        assert_eq!(prepared.decisions[1].mode, MediaMode::Reference);
        assert!(prepared.decisions[1].reason.contains("agregado de bytes"));

        let mut store = MemoryStore::default();
        let first = ContentPart::Image(part(store.put("first", PNG), None, vec![]));
        let second = ContentPart::Image(part(store.put("second", PNG), None, vec![]));
        let context = MediaExecutionContext::new(CapabilityResolver::new(), Arc::new(store))
            .with_max_media_parts(1);
        let prepared = context
            .prepare_content(
                "openai",
                "model",
                vec![first, second],
                ContentSite::UserMessage,
            )
            .await;
        assert_eq!(prepared.decisions[0].mode, MediaMode::Native);
        assert_eq!(prepared.decisions[1].mode, MediaMode::Reference);
        assert!(prepared.decisions[1].reason.contains("agregado de assets"));
    }

    #[tokio::test]
    async fn media_context_shares_budget_across_operation_inputs() {
        let mut store = MemoryStore::default();
        let first = ContentPart::Image(part(store.put("first", PNG), None, vec![]));
        let second = ContentPart::Image(part(store.put("second", PNG), None, vec![]));
        let context = MediaExecutionContext::new(CapabilityResolver::new(), Arc::new(store))
            .with_max_total_media_bytes(PNG.len() as u64);

        let prepared = context
            .prepare_contents(
                "openai",
                "model",
                vec![vec![first], vec![second]],
                ContentSite::UserMessage,
            )
            .await;
        assert_eq!(prepared[0].decisions[0].mode, MediaMode::Native);
        assert_eq!(prepared[1].decisions[0].mode, MediaMode::Reference);
    }

    #[tokio::test]
    async fn media_budget_is_shared_across_user_and_tool_messages_in_turn() {
        use crate::types::{ChatRequest, Message, MessageContent, MessageRole};

        let mut store = MemoryStore::default();
        let first = ContentPart::Image(part(store.put("first", PNG), None, vec![]));
        let second = ContentPart::Image(part(store.put("second", PNG), None, vec![]));
        let mut user = Message::text(MessageRole::User, "inspect");
        user.content = MessageContent::Parts(vec![first]);
        let mut tool = Message::text(MessageRole::Tool, "result");
        tool.content = MessageContent::Parts(vec![second]);
        let request = ChatRequest::new("model", vec![user, tool]);
        let context = MediaExecutionContext::new(CapabilityResolver::new(), Arc::new(store))
            .with_max_total_media_bytes(PNG.len() as u64);

        let prepared = context.prepare_request("openai", request).await;
        assert_eq!(prepared.decisions.len(), 2);
        assert_eq!(prepared.decisions[0].message_index, 0);
        assert_eq!(prepared.decisions[0].mode, MediaMode::Native);
        assert_eq!(prepared.decisions[1].message_index, 1);
        assert_eq!(prepared.decisions[1].mode, MediaMode::Reference);
    }

    #[tokio::test]
    async fn model_document_limit_applies_without_restricting_other_modalities() {
        let mut store = MemoryStore::default();
        let media = part(store.put("limited", PDF), Some("extracted text"), vec![]);
        let result = prepare_content_with_limits(
            vec![ContentPart::Document(media)],
            &caps(true, true),
            &store,
            "model-a",
            ContentSite::UserMessage,
            1024,
            MediaSizeLimits {
                document_bytes: Some(4),
                ..MediaSizeLimits::default()
            },
        )
        .await;
        assert_eq!(result.decisions[0].mode, MediaMode::Text);
        assert!(result.decisions[0].reason.contains("limite"));

        let limits = CapabilityResolver::new()
            .with_media_limits(
                "provider-a",
                "model-a",
                MediaSizeLimits {
                    document_bytes: Some(4),
                    ..MediaSizeLimits::default()
                },
            )
            .media_limits_for("provider-a", "model-a");
        assert_eq!(limits.document_bytes, Some(4));
        assert_eq!(limits.image_bytes, None);
        assert_eq!(
            CapabilityResolver::new()
                .with_media_limits(
                    "provider-a",
                    "model-a",
                    MediaSizeLimits {
                        document_bytes: Some(4),
                        ..MediaSizeLimits::default()
                    },
                )
                .media_limits_for("provider-a", "model-b")
                .document_bytes,
            None,
            "provider/model limits must not leak to sibling models"
        );
    }

    #[test]
    fn historico_serializado_nao_carrega_bytes() {
        let mut store = MemoryStore::default();
        let media = part(store.put("a", PNG), Some("nota"), vec![]);
        let json = serde_json::to_string(&ContentPart::Image(media.clone())).unwrap();
        assert!(!json.contains("data:"));
        assert!(!json.contains("base64"));
        let back: ContentPart = serde_json::from_str(&json).unwrap();
        assert_eq!(back, ContentPart::Image(media));
        assert!(json.contains("\"type\":\"image\""));
    }

    #[tokio::test]
    async fn execution_context_prepares_only_the_current_user_turn() {
        use std::sync::Arc;

        use crate::types::{ChatRequest, Message, MessageContent, MessageRole};

        let mut store = MemoryStore::default();
        let mut old = store.put("old", PDF);
        old.name = "old.pdf".into();
        let mut current = store.put("current", PDF);
        current.name = "current.pdf".into();
        let request = ChatRequest::new(
            "gemini-2.5-pro",
            vec![
                Message {
                    role: MessageRole::User,
                    content: MessageContent::Parts(vec![ContentPart::Document(part(
                        old,
                        Some("old text"),
                        vec![],
                    ))]),
                    tool_calls: Vec::new(),
                    tool_call_id: None,
                    name: None,
                    is_error: false,
                },
                Message::text(MessageRole::Assistant, "older response"),
                Message {
                    role: MessageRole::User,
                    content: MessageContent::Parts(vec![ContentPart::Document(part(
                        current,
                        None,
                        vec![],
                    ))]),
                    tool_calls: Vec::new(),
                    tool_call_id: None,
                    name: None,
                    is_error: false,
                },
            ],
        );
        let context = MediaExecutionContext::new(CapabilityResolver::new(), Arc::new(store));

        let prepared = context.prepare_request("google", request).await;
        assert!(matches!(
            &prepared.request.messages[0].content,
            MessageContent::Parts(parts) if matches!(&parts[0], ContentPart::Document(_))
        ));
        assert!(matches!(
            &prepared.request.messages[2].content,
            MessageContent::Parts(parts) if matches!(&parts[0], ContentPart::Inline(_))
        ));
        assert_eq!(prepared.decisions.len(), 1);
        assert_eq!(prepared.decisions[0].message_index, 2);
        assert_eq!(prepared.decisions[0].name, "current.pdf");
    }

    #[tokio::test]
    async fn partes_que_nao_sao_midia_passam_sem_mudanca() {
        let store = MemoryStore::default();
        let result = prepare_content(
            vec![text_part("oi".into())],
            &ModalityCapabilities::UNKNOWN,
            &store,
            "m",
            ContentSite::UserMessage,
        )
        .await;
        assert_eq!(result.parts, vec![text_part("oi".into())]);
        assert!(result.decisions.is_empty());
    }
}
