//! sparring embedded in Rust: play a FIX venue, drive a client against it and
//! check the report. The same shape works inside `#[tokio::test(flavor =
//! "multi_thread")]`.
//!
//! ```text
//! cargo run -p sparring-core --example new_order
//! ```

use std::{error::Error, net::SocketAddr, process::ExitCode, time::Duration};

use sparring_core::{Run, Scenario};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

const VENUE: &str = r#"
name: venue
protocol: fix44
actions:
  - recv: Logon
  - recv:
      NewOrderSingle:
        Side: { one_of: [Buy, Sell] }
        OrderQty: { regex: "^\\d+$" }
    as: order
  - send:
      ExecutionReport:
        OrderID: "EX-{{order.ClOrdID}}"
        ExecID: "EX-{{order.ClOrdID}}-1"
        ExecType: New
        OrdStatus: New
        ClOrdID: "{{order.ClOrdID}}"
        Symbol: "{{order.Symbol}}"
        Side: "{{order.Side}}"
        LeavesQty: "{{order.OrderQty}}"
        CumQty: 0
        AvgPx: 0
  - recv: Logout
  - expect_close
"#;

#[tokio::main(flavor = "multi_thread")]
async fn main() -> Result<ExitCode, Box<dyn Error>> {
    let run = Run::builder()
        .scenario(Scenario::from_yaml(VENUE)?)?
        .timeout(Duration::from_secs(10))
        .start()
        .await?;
    let address = run.address("venue").ok_or("venue has no address")?;

    place_order(address).await?;

    let report = run.finished().await;
    print!("{report}");
    Ok(if report.passed() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// The client under test: logon, one order, logout.
async fn place_order(address: SocketAddr) -> Result<(), Box<dyn Error>> {
    let mut stream = TcpStream::connect(address).await?;
    let mut buffer = Vec::new();
    // A fixed SendingTime and TransactTime keep the example short; a real client stamps the clock.
    const NOW: &str = "20261212-10:00:00.000";
    let header = |msg_type, seq| {
        [
            (35, msg_type),
            (49, "CLIENT"),
            (56, "EXCH"),
            (34, seq),
            (52, NOW),
        ]
    };

    stream
        .write_all(&frame(&header("A", "1"), &[(98, "0"), (108, "30")]))
        .await?;
    println!("< {}", read_message(&mut stream, &mut buffer).await?);

    let order = [
        (11, "ORD-1"),
        (55, "BTC-USD"),
        (54, "1"),
        (38, "100"),
        (40, "1"),
        (60, NOW),
    ];
    stream.write_all(&frame(&header("D", "2"), &order)).await?;
    println!("< {}", read_message(&mut stream, &mut buffer).await?);

    stream.write_all(&frame(&header("5", "3"), &[])).await?;
    println!("< {}", read_message(&mut stream, &mut buffer).await?);
    stream.shutdown().await?;
    Ok(())
}

/// `8=FIX.4.4|9=…|<fields>|10=…|`, with BodyLength and CheckSum computed.
fn frame(header: &[(u32, &str)], body: &[(u32, &str)]) -> Vec<u8> {
    let fields: String = header
        .iter()
        .chain(body)
        .map(|(tag, value)| format!("{tag}={value}\x01"))
        .collect();
    let mut message = format!("8=FIX.4.4\x019={}\x01{fields}", fields.len()).into_bytes();
    let checksum = message
        .iter()
        .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
    message.extend_from_slice(format!("10={checksum:03}\x01").as_bytes());
    message
}

/// The next message, shown with `|` for SOH.
async fn read_message(
    stream: &mut TcpStream,
    buffer: &mut Vec<u8>,
) -> Result<String, Box<dyn Error>> {
    loop {
        if let Some(at) = buffer.windows(4).position(|window| window == b"\x0110=") {
            let end = at + 8; // SOH, `10=`, three digits, SOH
            if buffer.len() >= end {
                let message: Vec<u8> = buffer.drain(..end).collect();
                return Ok(String::from_utf8_lossy(&message).replace('\x01', "|"));
            }
        }
        let mut chunk = [0; 4096];
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Err("sparring closed the connection".into());
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
}
