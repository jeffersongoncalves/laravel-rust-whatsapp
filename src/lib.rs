//! WhatsApp messages from a Laravel for Rust app through the Evolution API, and one-time sign-in
//! codes sent there: the code is hashed in the session, expires, and is single use, and sends are
//! rate limited.
//!
//! It replaces wallacemartinss/filament-whatsapp-conector (the Evolution API client) and the code
//! logic of jeffersongoncalves/filament-multifactor-whatsapp.

use std::sync::Arc;
use std::time::Duration;

use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::http::client::PendingRequest;
use laravel::rate_limit::{self, Limit};
use laravel::session::Session;
use serde_json::{Value, json};

type MessageFn = Arc<dyn Fn(&str, Duration) -> String + Send + Sync>;
type CodeFn = Arc<dyn Fn() -> String + Send + Sync>;

/// The Evolution API connection and the code settings.
#[derive(Clone)]
pub struct WhatsappConfig {
    /// `EVOLUTION_API_URL`, the Evolution API server.
    pub url: String,
    /// `EVOLUTION_API_KEY`, sent as the `apikey` header.
    pub api_key: String,
    /// `EVOLUTION_API_INSTANCE`, the connected WhatsApp instance.
    pub instance: String,
    /// Default 10 s.
    pub timeout: Duration,
    /// `WHATSAPP_CODE_EXPIRY_MINUTES`, default 4 minutes.
    pub code_expiry: Duration,
    /// How many codes a user may be sent per minute, default 2 (like PHP).
    pub max_sends: u32,
    /// Builds the code message, default [`default_message`].
    pub message: MessageFn,
    /// Makes a code, default [`six_digits`].
    pub generate_code: CodeFn,
}

impl Default for WhatsappConfig {
    fn default() -> Self {
        Self {
            url: String::new(),
            api_key: String::new(),
            instance: String::new(),
            timeout: Duration::from_secs(10),
            code_expiry: Duration::from_secs(4 * 60),
            max_sends: 2,
            message: Arc::new(default_message),
            generate_code: Arc::new(six_digits),
        }
    }
}

fn config() -> WhatsappConfig {
    laravel::config::config()
        .section::<WhatsappConfig>()
        .clone()
}

/// `Your sign-in code is: 123456. This code will expire in 4 minutes.`
#[must_use]
pub fn default_message(code: &str, expiry: Duration) -> String {
    let minutes = expiry.as_secs() / 60;
    if minutes <= 1 {
        format!("Your sign-in code is: {code}. This code will expire in a minute.")
    } else {
        format!("Your sign-in code is: {code}. This code will expire in {minutes} minutes.")
    }
}

/// A random code from `000000` to `999999`.
#[must_use]
pub fn six_digits() -> String {
    // ponytail: modulo bias of u32 % 10^6 is under 0.03%, fine for a short-lived code.
    let n = getrandom::u32().expect("the OS random source works") % 1_000_000;
    format!("{n:06}")
}

/// The error message when the Evolution API URL, key or instance is missing.
pub const NOT_CONFIGURED: &str =
    "whatsapp: EVOLUTION_API_URL, EVOLUTION_API_KEY and EVOLUTION_API_INSTANCE are required";

fn client(config: &WhatsappConfig) -> laravel::Result<PendingRequest> {
    if config.url.is_empty() || config.api_key.is_empty() || config.instance.is_empty() {
        return Err(laravel::Error::msg(NOT_CONFIGURED));
    }
    Ok(PendingRequest::new()
        .base_url(config.url.trim_end_matches('/'))
        .header("apikey", &config.api_key)
        .accept_json()
        .timeout(config.timeout))
}

/// Keeps the digits of a phone number: `+55 (11) 99999-0000` → `5511999990000`.
#[must_use]
pub fn number(phone: &str) -> String {
    phone.chars().filter(char::is_ascii_digit).collect()
}

/// Sends a text message to a phone number (digits with country code).
///
/// # Errors
///
/// [`NOT_CONFIGURED`], a phone without digits, a failed request, or the API's status and body
/// when it answers outside `2xx`.
pub async fn send_text(phone: &str, text: &str) -> laravel::Result<()> {
    let config = config();
    let request = client(&config)?;
    let number = number(phone);
    if number.is_empty() {
        return Err(laravel::Error::msg(format!(
            "whatsapp: phone {phone:?} has no digits"
        )));
    }
    let response = request
        .post(format!("/message/sendText/{}", config.instance))
        .json(json!({ "number": number, "text": text }))
        .send()
        .await
        .map_err(|e| laravel::Error::msg(e.to_string()))?;
    if response.failed() {
        return Err(laravel::Error::msg(format!(
            "whatsapp: Evolution API answered {}: {}",
            response.status().as_u16(),
            response.text()
        )));
    }
    Ok(())
}

/// The instance connection state: `open`, `connecting` or `close`.
///
/// # Errors
///
/// As [`send_text`].
pub async fn state() -> laravel::Result<String> {
    let config = config();
    let response = client(&config)?
        .get(format!("/instance/connectionState/{}", config.instance))
        .ensure_successful()
        .send()
        .await
        .map_err(|e| laravel::Error::msg(e.to_string()))?;
    let body: Value = response
        .json()
        .map_err(|e| laravel::Error::msg(e.to_string()))?;
    Ok(body["instance"]["state"]
        .as_str()
        .unwrap_or_default()
        .to_owned())
}

const SESSION_CODE: &str = "whatsapp_authentication_code";
const SESSION_EXPIRES: &str = "whatsapp_authentication_code_expires_at";

/// Sends a new sign-in code to `phone` and keeps its hash in the session, for the user `user_id`
/// (the rate-limit key). Returns `false`, without sending, when the user was already sent
/// `max_sends` codes this minute.
///
/// # Errors
///
/// As [`send_text`], or when hashing or the cache fails.
pub async fn send_code(session: &Session, user_id: &str, phone: &str) -> laravel::Result<bool> {
    let config = config();
    let key = format!("whatsapp_authentication.{user_id}");
    if rate_limit::attempt(&key, Limit::per_minute(config.max_sends.max(1)))
        .await?
        .is_err()
    {
        return Ok(false);
    }
    let code = (config.generate_code)();
    let hashed = laravel::hash::make(&code).await?;
    let expiry = i64::try_from(config.code_expiry.as_secs()).unwrap_or(i64::MAX);
    session.put(SESSION_CODE, hashed.as_str());
    session.put(
        SESSION_EXPIRES,
        laravel::now()
            .timestamp()
            .as_second()
            .saturating_add(expiry),
    );
    if let Err(e) = send_text(phone, &(config.message)(&code, config.code_expiry)).await {
        session.forget(SESSION_CODE);
        session.forget(SESSION_EXPIRES);
        return Err(e);
    }
    Ok(true)
}

/// Checks a code against the pending one. A match ends the pending code, so a code works once.
pub async fn verify_code(session: &Session, code: &str) -> bool {
    let (Some(hashed), Some(expires)) = (
        session.get::<String>(SESSION_CODE),
        session.get::<i64>(SESSION_EXPIRES),
    ) else {
        return false;
    };
    if laravel::now().timestamp().as_second() > expires
        || !laravel::hash::check(code.trim(), &hashed).await
    {
        return false;
    }
    session.forget(SESSION_CODE);
    session.forget(SESSION_EXPIRES);
    true
}

/// Reads `EVOLUTION_API_*` and `WHATSAPP_CODE_EXPIRY_MINUTES`.
#[derive(Default)]
pub struct WhatsappServiceProvider {
    message: Option<MessageFn>,
    generate_code: Option<CodeFn>,
}

impl WhatsappServiceProvider {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the code message (translations).
    #[must_use]
    pub fn message(mut self, f: impl Fn(&str, Duration) -> String + Send + Sync + 'static) -> Self {
        self.message = Some(Arc::new(f));
        self
    }

    /// Replaces the code generator.
    #[must_use]
    pub fn generate_code(mut self, f: impl Fn() -> String + Send + Sync + 'static) -> Self {
        self.generate_code = Some(Arc::new(f));
        self
    }
}

impl ServiceProvider for WhatsappServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        let defaults = WhatsappConfig::default();
        let minutes: u64 = env.get("WHATSAPP_CODE_EXPIRY_MINUTES").unwrap_or(4);
        config.set(WhatsappConfig {
            url: env.get("EVOLUTION_API_URL").unwrap_or_default(),
            api_key: env.get("EVOLUTION_API_KEY").unwrap_or_default(),
            instance: env.get("EVOLUTION_API_INSTANCE").unwrap_or_default(),
            code_expiry: Duration::from_secs(minutes * 60),
            message: self.message.clone().unwrap_or(defaults.message.clone()),
            generate_code: self
                .generate_code
                .clone()
                .unwrap_or(defaults.generate_code.clone()),
            ..defaults
        });
    }

    fn register(&self, _app: &mut Registrar) {}
}
