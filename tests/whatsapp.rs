use laravel::config::Env;
use laravel::http::client;
use laravel::session::Session;
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use laravel_rust_whatsapp::{
    NOT_CONFIGURED, WhatsappServiceProvider, send_code, send_text, state, verify_code,
};
use serde_json::{Value, json};

const CONFIGURED: [(&str, &str); 3] = [
    ("EVOLUTION_API_URL", "https://evo.example.com/"),
    ("EVOLUTION_API_KEY", "key"),
    ("EVOLUTION_API_INSTANCE", "main"),
];

fn new_app(extra: &[(&str, &str)]) -> Application {
    let mut env = vec![
        ("APP_ENV", "testing"),
        (
            "APP_KEY",
            "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        ),
        ("SESSION_DRIVER", "memory"),
        ("CACHE_STORE", "memory"),
        ("BCRYPT_ROUNDS", "4"),
    ];
    env.extend_from_slice(extra);
    Application::configure()
        .replace_env(Env::from_iter(env))
        .with_providers(|providers| {
            providers.add(WhatsappServiceProvider::new().generate_code(|| "123456".to_owned()));
        })
        .with_routing(|route, _| {
            route.web(|route| {
                route.get("/send", |session: Session| async move {
                    send_code(&session, "7", "5511999990000")
                        .await
                        .map(|sent| sent.to_string())
                });
                route.get("/verify/good", |session: Session| async move {
                    verify_code(&session, "123456").await.to_string()
                });
                route.get("/verify/bad", |session: Session| async move {
                    verify_code(&session, "000000").await.to_string()
                });
            });
        })
        .create()
}

#[tokio::test]
async fn send_text_and_state() -> laravel::Result<()> {
    new_app(&CONFIGURED)
        .scope(async || {
            let http = client::fake()
                .with(
                    "evo.example.com/message/sendText/main",
                    json!({ "status": "PENDING" }),
                )
                .with(
                    "evo.example.com/instance/connectionState/main",
                    json!({ "instance": { "state": "open" } }),
                );
            send_text("+55 (11) 99999-0000", "hi").await?;
            let sent = &http.sent()[0];
            assert_eq!(sent.header("apikey"), Some("key"));
            assert_eq!(
                sent.json::<Value>().unwrap(),
                json!({ "number": "5511999990000", "text": "hi" })
            );
            assert_eq!(state().await?, "open");
            assert!(send_text("abc", "hi").await.is_err());
            Ok(())
        })
        .await
}

#[tokio::test]
async fn not_configured_and_api_error() -> laravel::Result<()> {
    new_app(&[])
        .scope(async || {
            let err = send_text("1", "x").await.unwrap_err();
            assert!(err.to_string().contains(NOT_CONFIGURED), "{err}");
            Ok::<(), laravel::Error>(())
        })
        .await?;
    new_app(&CONFIGURED)
        .scope(async || {
            let _http = client::fake().with(
                "evo.example.com/*",
                client::response().status(400).json(json!({ "error": "x" })),
            );
            assert!(send_text("1", "x").await.is_err(), "400 accepted");
            Ok(())
        })
        .await
}

#[tokio::test]
async fn code_flow() -> laravel::Result<()> {
    let app = new_app(&CONFIGURED);
    let http = app
        .scope(async || {
            Ok::<_, laravel::Error>(client::fake().with("evo.example.com/*", json!({})))
        })
        .await?;

    let first = app.get("/send").await;
    assert_eq!(first.text(), "true");
    let body: Value = http.sent()[0].json().unwrap();
    assert_eq!(
        body["text"],
        "Your sign-in code is: 123456. This code will expire in 4 minutes."
    );
    let get = |uri: &'static str, from| app.get(uri).with_cookies_from(from);
    let bad = get("/verify/bad", &first).await;
    assert_eq!(bad.text(), "false");
    let good = get("/verify/good", &bad).await;
    assert_eq!(good.text(), "true");
    let again = get("/verify/good", &good).await;
    assert_eq!(again.text(), "false", "single use");

    // A second send this minute is allowed, a third is not.
    let second = get("/send", &again).await;
    assert_eq!(second.text(), "true");
    assert_eq!(get("/send", &second).await.text(), "false");

    // Expired codes are refused.
    app.travel(5.minutes());
    assert_eq!(get("/verify/good", &second).await.text(), "false");
    Ok(())
}
