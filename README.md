![Laravel Rust WhatsApp](banners/laravel-rust-whatsapp.png)

# Laravel Rust WhatsApp

[![Release](https://img.shields.io/github/v/release/jeffersongoncalves/laravel-rust-whatsapp?style=flat-square)](https://github.com/jeffersongoncalves/laravel-rust-whatsapp/releases)
[![Tests](https://img.shields.io/github/actions/workflow/status/jeffersongoncalves/laravel-rust-whatsapp/tests.yml?branch=main&label=tests&style=flat-square)](https://github.com/jeffersongoncalves/laravel-rust-whatsapp/actions/workflows/tests.yml)
[![License](https://img.shields.io/github/license/jeffersongoncalves/laravel-rust-whatsapp?style=flat-square)](LICENSE.md)

WhatsApp messages from a [Laravel for Rust](https://laravel.com/rust/docs) app through the [Evolution API](https://doc.evolution-api.com), and one-time sign-in codes sent there: the code is hashed in the session, expires, and is single use, and sends are rate limited.

It replaces wallacemartinss/filament-whatsapp-conector (the Evolution API client) and the code logic of [filament-multifactor-whatsapp](https://github.com/jeffersongoncalves/filament-multifactor-whatsapp). Same design as [laravel-go-whatsapp](https://github.com/jeffersongoncalves/laravel-go-whatsapp).

> Laravel for Rust is in beta (0.x). This crate follows it and may break with it until 1.0.

## Installation

```toml
[dependencies]
jeffersongoncalves-laravel-rust-whatsapp = "0.1"
```

```rust
use laravel_rust_whatsapp::WhatsappServiceProvider;

providers.add(WhatsappServiceProvider::new());
// .message(|code, expiry| format!("Seu código é {code}"))   translations
// .generate_code(|| "123456".into())                         tests
```

| Env | Default | |
|---|---|---|
| `EVOLUTION_API_URL` | | Evolution API server |
| `EVOLUTION_API_KEY` | | sent as the `apikey` header |
| `EVOLUTION_API_INSTANCE` | | the connected WhatsApp instance |
| `WHATSAPP_CODE_EXPIRY_MINUTES` | `4` | how long a code lasts |

A user may be sent 2 codes a minute (`max_sends`). API calls time out after 10 seconds.

## Usage

```rust
use laravel::session::Session;
use laravel_rust_whatsapp::*;

send_text("+55 (11) 99999-0000", "Hello").await?;    // digits only are sent: 5511999990000
state().await?;                                       // "open", "connecting" or "close"

// Sign-in codes, in `web` routes (they need the session):
async fn send(session: Session) -> laravel::Result<String> {
    let sent = send_code(&session, &user_id, &phone).await?; // false = rate limited, nothing sent
    Ok(sent.to_string())
}
async fn verify(session: Session) -> String {
    verify_code(&session, &code).await.to_string()   // true once; expired or wrong = false
}
```

The code is a random 6-digit number; the session keeps only its bcrypt hash and expiry. Message: "Your sign-in code is: 123456. This code will expire in 4 minutes."

## Errors

The PHP connector returns `null` on failure; here every call returns `Err`: missing configuration (`NOT_CONFIGURED`), a phone without digits, a failed request, or the API's status and body when it answers outside `2xx`. When sending a code fails, the pending code is forgotten.

## Testing

```bash
cargo test
```

## License

MIT. See [LICENSE.md](LICENSE.md).
