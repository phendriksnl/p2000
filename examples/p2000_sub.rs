//! Eenvoudige Zenoh-client om de P2000-stroom te bekijken.
//!
//!   cargo run --example p2000_sub -- [key-expr] [connect-endpoint]
//!   cargo run --example p2000_sub -- 'p2000/**' tcp/10.10.30.144:7447
//!   cargo run --example p2000_sub -- history tcp/10.10.30.144:7447   # opvragen history
//!   cargo run --example p2000_sub -- put:<key>=<waarde> tcp/...        # publiceren (bijv. ACL testen)

use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).with_writer(std::io::stderr).init();
    let mut a = std::env::args().skip(1);
    let key = a.next().unwrap_or_else(|| "p2000/**".into());
    let mut cfg = zenoh::Config::default();
    if let Some(ep) = a.next() {
        // Met een expliciet endpoint als client: alles via die router (en diens ACL),
        // geen directe peer-verbindingen via gossip.
        cfg.insert_json5("mode", r#""client""#)?;
        cfg.insert_json5("connect/endpoints", &format!("[\"{ep}\"]"))?;
    }
    let s = zenoh::open(cfg).await?;

    if let Some((k, v)) = key.strip_prefix("put:").and_then(|kv| kv.split_once('=')) {
        tokio::time::sleep(Duration::from_secs(1)).await;
        s.put(k, v.to_string()).await?;
        // even wachten zodat de put echt verstuurd wordt
        tokio::time::sleep(Duration::from_secs(1)).await;
        eprintln!("put {k} verstuurd");
        return Ok(());
    }

    if key == "history" {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let replies = s.get("p2000/*/history").await?;
        while let Ok(r) = replies.recv_async().await {
            if let Ok(sample) = r.result() {
                println!("{} => {}", sample.key_expr(), sample.payload().try_to_string()?);
            }
        }
        return Ok(());
    }

    let sub = s.declare_subscriber(&key).await?;
    eprintln!("luisteren op {key} ...");
    while let Ok(sample) = sub.recv_async().await {
        let p = sample.payload().try_to_string().map(|c| c.into_owned()).unwrap_or_else(|_| "<binair>".into());
        println!("{} => {}", sample.key_expr(), p);
    }
    Ok(())
}
