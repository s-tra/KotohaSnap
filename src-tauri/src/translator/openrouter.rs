use std::path::Path;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use base64::Engine as _;
use reqwest::StatusCode;
use serde::Deserialize;
use serde_json::json;

use super::Translator;
use crate::image_utils;

const API_URL: &str = "https://openrouter.ai/api/v1/chat/completions";
pub const MODELS_URL: &str =
    "https://openrouter.ai/api/v1/models?input_modalities=image&output_modalities=text";
pub const DEFAULT_MODEL: &str = "openai/gpt-6-luna";
const MAX_TOKENS: u32 = 1024;
const REQUEST_TIMEOUT_SECS: u64 = 60;
const CONNECT_TIMEOUT_SECS: u64 = 10;

#[derive(Deserialize)]
struct Response {
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    message: ChoiceMessage,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct ChoiceMessage {
    content: Option<String>,
}

pub struct OpenRouterTranslator {
    api_key: String,
    model: String,
    client: reqwest::Client,
}

impl OpenRouterTranslator {
    pub fn new(api_key: &str, model: &str) -> Self {
        let model = model.trim();
        Self {
            api_key: api_key.trim().to_string(),
            model: if model.is_empty() {
                DEFAULT_MODEL
            } else {
                model
            }
            .to_string(),
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
                .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
                .build()
                .expect("reqwest::Client の構築に失敗しました"),
        }
    }
}

#[async_trait]
impl Translator for OpenRouterTranslator {
    async fn translate(&self, image_path: &Path, prompt: &str) -> Result<String> {
        if self.api_key.is_empty() {
            return Err(anyhow!(
                "OpenRouter の API キーが設定されていません。設定画面で入力してください。"
            ));
        }

        let (image_bytes, mime) = image_utils::load_and_prepare(image_path).await?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(image_bytes);
        let data_url = format!("data:{mime};base64,{encoded}");
        let mut body = json!({
            "model": self.model,
            "max_tokens": MAX_TOKENS,
            "messages": [{
                "role": "user",
                "content": [
                    { "type": "text", "text": prompt },
                    { "type": "image_url", "image_url": { "url": data_url } }
                ]
            }]
        });
        if self.model == DEFAULT_MODEL {
            body["reasoning"] = json!({ "effort": "none" });
        }

        let response = self
            .client
            .post(API_URL)
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .context("OpenRouter API へのリクエストに失敗しました")?;

        let status = response.status();
        if !status.is_success() {
            let message = match status {
                StatusCode::UNAUTHORIZED => "API キーを確認してください。",
                StatusCode::PAYMENT_REQUIRED => "アカウントのクレジット残高を確認してください。",
                StatusCode::FORBIDDEN => "API キーの権限や利用上限を確認してください。",
                StatusCode::TOO_MANY_REQUESTS => {
                    "レート制限に達しました。時間をおいて試してください。"
                }
                StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND => {
                    "画像入力に対応した利用可能なモデルを選択してください。"
                }
                _ => "翻訳リクエストに失敗しました。",
            };
            return Err(anyhow!("OpenRouter API エラー (HTTP {status}): {message}"));
        }

        let parsed: Response = response
            .json()
            .await
            .context("OpenRouter API レスポンスを読み取れませんでした")?;
        let choice = parsed
            .choices
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("OpenRouter API レスポンスに翻訳結果がありませんでした"))?;
        if choice.finish_reason.as_deref() == Some("error") {
            return Err(anyhow!("OpenRouter のモデルが翻訳を完了できませんでした"));
        }
        choice
            .message
            .content
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| anyhow!("OpenRouter API レスポンスに翻訳テキストがありませんでした"))
    }

    fn name(&self) -> &str {
        "openrouter"
    }

    fn model_name(&self) -> &str {
        &self.model
    }
}
