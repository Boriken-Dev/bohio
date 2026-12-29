//! The console against a controller played here, over a pipe in memory.

use tokio::io::{DuplexStream, duplex};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::protocol::Role;

use super::*;

const TOKEN: &str = "186185067163102139123171";
const GOODBYE: &[u8] = &[0xf7, 0, 0xf9];

type Far = WebSocketStream<DuplexStream>;

async fn say(far: &mut Far, bytes: &[u8]) {
    far.send(Message::binary(bytes.to_vec())).await.unwrap();
}

async fn hear(far: &mut Far) -> Vec<u8> {
    loop {
        if let Message::Binary(data) = far.next().await.unwrap().unwrap() {
            return data.into();
        }
    }
}

/// Lets a client in, up to its first request for a picture. The vendor speaks in between.
async fn welcome(far: &mut Far) {
    say(far, &[0xf7, 0xb3]).await;
    let key = hear(far).await;
    assert_eq!(
        (&key[..2], &key[2..26]),
        (&[0xf7, 0xb3][..], TOKEN.as_bytes())
    );
    say(far, b"RFB 003.008\n").await;
    assert_eq!(hear(far).await, b"RFB 003.008\n");
    let mut identity = vec![0; 47];
    identity[..2].copy_from_slice(&[0xf7, 0xac]);
    identity[38] = 22;
    say(far, &identity).await;
    say(far, &[1, 1]).await;
    assert_eq!(hear(far).await, [1]);
    say(far, &[0; 4]).await;
    assert_eq!(hear(far).await, [1]);
    let mut desktop = vec![
        0, 2, 0, 1, 16, 16, 0, 1, 0, 31, 0, 31, 0, 31, 11, 6, 0, 0, 0, 0,
    ];
    desktop.extend(b"\0\0\0\x07OpenVNC");
    say(far, &desktop).await;
}

async fn pair() -> (WebSocketStream<DuplexStream>, Far) {
    let (near, far) = duplex(100);
    (
        WebSocketStream::from_raw_socket(near, Role::Client, None).await,
        WebSocketStream::from_raw_socket(far, Role::Server, None).await,
    )
}

/// A console, and what `rest` makes of the controller once it is open.
async fn opened<F, T>(
    rest: impl FnOnce(Far) -> F + Send + 'static,
) -> (Console<DuplexStream>, JoinHandle<T>)
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    let (near, mut far) = pair().await;
    let far = tokio::spawn(async move {
        welcome(&mut far).await;
        rest(far).await
    });
    (Console::begin(near, TOKEN).await.unwrap(), far)
}

#[tokio::test]
async fn a_console_shows_its_picture_and_takes_a_key() {
    let (mut console, far) = opened(|mut far| async move {
        // Each of its messages comes alone, and nothing asks for other pixels.
        assert_eq!(
            hear(&mut far).await,
            [2, 0, 0, 3, 0, 0, 0, 5, 0, 0, 0, 1, 0, 0, 0, 0]
        );
        assert_eq!(hear(&mut far).await, [3, 0, 0, 0, 0, 0, 0, 2, 0, 1]);
        // Red and white, cut in the middle, with a message of the vendor's in the cut.
        say(&mut far, &[0, 0, 0, 1, 0, 0, 0, 0, 0, 2, 0, 1, 0, 0]).await;
        say(&mut far, &[0xf7, 0xa1, 1]).await;
        say(&mut far, &[0, 0, 0x00, 0xf8, 0xdf, 0xff]).await;
        let key = loop {
            let message = hear(&mut far).await;
            if message[0] != 3 {
                break message;
            }
        };
        assert_eq!(key, [4, 1, 0, 0, 0, 0, 0, 0x61]);
        while hear(&mut far).await != GOODBYE {}
    })
    .await;
    let controls = console.controls();
    let mut told = Vec::new();
    loop {
        let event = console.next_event().await.unwrap().unwrap();
        let shown = matches!(event, ConsoleEvent::Desktop(coqui_vnc::Event::Updated(_)));
        told.push(event);
        if shown {
            break;
        }
    }
    assert!(matches!(
        told[0],
        ConsoleEvent::Identity { client_id: 22, .. }
    ));
    assert!(matches!(told[1], ConsoleEvent::HostPower(1)));
    let pixels = controls.act(|desktop| desktop.picture().pixels().to_vec());
    assert_eq!(pixels, [0, 0, 255, 255, 255, 255, 255, 255]);
    controls.act(|desktop| desktop.key(coqui_vnc::Key::new(0x61), true));
    let waited = timeout(Duration::from_millis(200), console.next_event()).await;
    assert!(waited.is_err(), "there is nothing more to tell");
    console.close().await.unwrap();
    far.await.unwrap();
}

#[tokio::test]
async fn a_refused_token_and_a_console_that_is_shared_are_told() {
    let (near, mut far) = pair().await;
    say(&mut far, &[0xf7, 0xa9, 3]).await;
    let refused = Console::begin(near, TOKEN).await;
    assert!(matches!(refused, Err(Error::Auth(_))));

    let (mut console, _far) = opened(|mut far| async move {
        say(&mut far, &[0xf7, 0xa4]).await;
        far
    })
    .await;
    while !matches!(
        console.next_event().await.unwrap().unwrap(),
        ConsoleEvent::SessionShared
    ) {}
}

#[tokio::test]
async fn a_console_that_is_dropped_says_goodbye() {
    let (console, far) =
        opened(|mut far| async move { while hear(&mut far).await != GOODBYE {} }).await;
    drop(console);
    timeout(Duration::from_secs(5), far).await.unwrap().unwrap();

    // One that breaks off in the middle of the login has taken a console too.
    let (near, mut far) = pair().await;
    let opening = tokio::spawn(Console::begin(near, TOKEN));
    say(&mut far, &[0xf7, 0xb3]).await;
    hear(&mut far).await;
    say(&mut far, b"nothing of VNC").await;
    assert!(opening.await.unwrap().is_err());
    assert_eq!(hear(&mut far).await, GOODBYE);
}

#[tokio::test(start_paused = true)]
async fn a_quiet_controller_hears_from_the_console() {
    let (mut console, far) = opened(|mut far| async move {
        let (mut requests, mut beats) = (0, 0);
        while beats < 2 {
            match hear(&mut far).await[..] {
                [3, 1, ..] => requests += 1,
                [0xf7, 0, 0xf6] => beats += 1,
                _ => {}
            }
        }
        // It threatens to end the console, and wants an answer at once.
        say(&mut far, &[0xf7, 0xa9, 15]).await;
        while !hear(&mut far).await.starts_with(&[0xf7, 0, 0xf6]) {}
        requests
    })
    .await;
    let waiting =
        tokio::spawn(async move { while let Ok(Some(_)) = console.next_event().await {} });
    let requests = far.await.unwrap();
    assert!(
        (35..=41).contains(&requests),
        "{requests} requests in 40 seconds"
    );
    waiting.await.unwrap();
}

#[test]
fn what_a_client_says_is_cut_into_its_messages() {
    let parts: [&[u8]; 5] = [
        &[2, 0, 0, 2, 0, 0, 0, 5, 0, 0, 0, 0],
        &[3, 0, 0, 0, 0, 0, 0, 2, 0, 1],
        &[4, 1, 0, 0, 0, 0, 0, 1],
        &[5, 0, 0, 1, 0, 1],
        &[0; 20],
    ];
    assert_eq!(messages(&parts.concat()), parts);
    assert!(messages(&[]).is_empty());
    assert_eq!(messages(&[2, 0xff]), [[2, 0xff]]);
}
