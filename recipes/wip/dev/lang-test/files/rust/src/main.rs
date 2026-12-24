// serde, tokio and regex on Redox. Each part checks its results and is timed.
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

type Error = Box<dyn std::error::Error + Send + Sync>;

#[derive(Serialize, Deserialize, PartialEq, Debug, Clone)]
struct Record {
    id: u32,
    name: String,
    score: f64,
    tags: Vec<String>,
    parent: Option<u32>,
}

fn check(ok: bool, what: &str) -> Result<(), Error> {
    if ok { Ok(()) } else { Err(what.into()) }
}

fn std_primes() -> Result<(), Error> {
    const N: usize = 20_000_000;
    let mut composite = vec![false; N + 1];
    let mut i = 2;
    while i * i <= N {
        if !composite[i] {
            (i * i..=N).step_by(i).for_each(|j| composite[j] = true);
        }
        i += 1;
    }
    let primes = composite[2..].iter().filter(|c| !**c).count();
    check(primes == 1_270_607, "number of primes below 20 million")
}

fn std_threads() -> Result<(), Error> {
    let parts: Vec<_> = (0..8u64)
        .map(|t| std::thread::spawn(move || (0..20_000_000u64).filter(|i| i % 8 == t).sum::<u64>()))
        .collect();
    let mut sum = 0;
    for p in parts {
        sum += p.join().map_err(|_| "a thread panicked")?;
    }
    check(sum == 199_999_990_000_000, "sum over 8 threads")
}

fn serde_json_round_trip() -> Result<(), Error> {
    let records: Vec<Record> = (0..100_000)
        .map(|id| Record {
            id,
            name: format!("record \"{id}\" 記錄"),
            score: f64::from(id) / 8.0,
            tags: vec!["a".into(), format!("t{}", id % 10)],
            parent: id.checked_sub(1),
        })
        .collect();
    let text = serde_json::to_string(&records)?;
    let back: Vec<Record> = serde_json::from_str(&text)?;
    check(back == records, "JSON round trip")?;
    check(serde_json::from_str::<Record>("{\"id\": \"x\"}").is_err(), "wrong type is refused")
}

fn regex_search() -> Result<(), Error> {
    let log: String = (0..100_000)
        .map(|i| format!("2026-12-{:02} host{} GET /item/{} {}\n", i % 28 + 1, i % 5, i, if i % 10 == 0 { 404 } else { 200 }))
        .collect();
    let re = Regex::new(r"(?m)^(\d{4})-(\d\d)-(\d\d) (host\d) GET /item/(\d+) (404)$")?;
    let mut by_host = BTreeMap::<&str, u32>::new();
    for c in re.captures_iter(&log) {
        *by_host.entry(c.get(4).ok_or("no group")?.as_str()).or_default() += 1;
    }
    // Multiples of 10 are all on host0
    check(by_host.len() == 1 && by_host["host0"] == 10_000, "404s by host")?;
    let swapped = Regex::new(r"(\w+)@(\w+)")?.replace_all("a@b c@d", "$2@$1");
    check(swapped == "b@a d@c", "replace_all")
}

async fn tokio_tasks() -> Result<(), Error> {
    let start = Instant::now();
    let total = Arc::new(tokio::sync::Mutex::new(0u64));
    let tasks: Vec<_> = (0..10_000u64)
        .map(|i| {
            let total = total.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(100)).await;
                *total.lock().await += i;
            })
        })
        .collect();
    for t in tasks {
        t.await?;
    }
    check(*total.lock().await == 49_995_000, "sum of 10,000 tasks")?;
    check(start.elapsed() < Duration::from_secs(5), "the tasks slept at the same time")
}

// The sockets are made with std, as mio 1.2.6, which tokio uses, does not make its own
// non-blocking on Redox: TcpListener::bind and TcpStream::connect of tokio's hang there.
async fn connect(addr: std::net::SocketAddr) -> Result<TcpStream, Error> {
    let stream = tokio::task::spawn_blocking(move || std::net::TcpStream::connect(addr)).await??;
    stream.set_nonblocking(true)?;
    Ok(TcpStream::from_std(stream)?)
}

async fn tokio_tcp() -> Result<(), Error> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let listener = TcpListener::from_std(listener)?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0; 1024];
                while let Ok(n @ 1..) = s.read(&mut buf).await {
                    if s.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    let clients: Vec<_> = (0..20u8)
        .map(|c| {
            tokio::spawn(async move {
                let mut s = connect(addr).await?;
                for round in 0..50u8 {
                    let sent = [c ^ round; 1000];
                    s.write_all(&sent).await?;
                    let mut got = [0; 1000];
                    s.read_exact(&mut got).await?;
                    check(got == sent, "echo")?;
                }
                Ok::<_, Error>(())
            })
        })
        .collect();
    for c in clients {
        c.await??;
    }
    Ok(())
}

fn main() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap();
    let mut failed = 0;
    let mut run = |name: &str, test: &dyn Fn() -> Result<(), Error>| {
        let start = Instant::now();
        let result = test();
        let ms = start.elapsed().as_millis();
        match result {
            Ok(()) => println!("PASS rust {name} {ms} ms"),
            Err(e) => {
                println!("FAIL rust {name} {ms} ms: {e}");
                failed += 1;
            }
        }
    };
    run("std-primes", &std_primes);
    run("std-threads", &std_threads);
    run("serde-json", &serde_json_round_trip);
    run("regex", &regex_search);
    run("tokio-tasks", &|| rt.block_on(async { tokio::time::timeout(Duration::from_secs(60), tokio_tasks()).await? }));
    run("tokio-tcp", &|| rt.block_on(async { tokio::time::timeout(Duration::from_secs(60), tokio_tcp()).await? }));
    println!("rust: {}", if failed == 0 { "OK" } else { "FAILED" });
    std::process::exit(i32::from(failed != 0));
}
