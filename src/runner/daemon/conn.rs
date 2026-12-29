//! The WebSocket plumbing the daemon and the k8s job runner share (split from `daemon/mod.rs`,
//! Fáze 9): dialling the server with a token in the `Authorization` header, reading a frame,
//! sending one without losing it when the socket breaks.

use anyhow::{Context, Result, bail};
use futures::SinkExt;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::runner::protocol::{RunnerFrame, ServerFrame, max_message_bytes};
use crate::secret::Secret;

pub type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Opens the connection with `token`; frames up to the size a job of `max_output_bytes` needs.
pub async fn dial(url: &url::Url, token: &Secret, max_output_bytes: usize) -> Result<Ws> {
    let mut request = url.as_str().into_client_request()?;
    request.headers_mut().insert(
        http::header::AUTHORIZATION,
        token
            .clone()
            .into_header_value("Bearer ")
            .context("the token is not a header value")?,
    );
    let max = max_message_bytes(max_output_bytes as u64) as usize;
    let ws_cfg = WebSocketConfig::default()
        .max_message_size(Some(max))
        .max_frame_size(Some(max));
    let (ws, _) = tokio_tungstenite::connect_async_with_config(request, Some(ws_cfg), false)
        .await
        .context("connecting to the server")?;
    Ok(ws)
}

/// The server answered the upgrade with an HTTP status (a `401`): trying again will not help.
pub fn is_refusal(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        matches!(
            c.downcast_ref::<tokio_tungstenite::tungstenite::Error>(),
            Some(tokio_tungstenite::tungstenite::Error::Http(_))
        )
    })
}

pub fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|h| h.trim().to_owned())
        .unwrap_or_else(|_| "unknown".to_owned())
}

/// Sends a frame taken off the queue; if the socket broke, keeps it in `pending` for the next
/// connection (a lost `finish` would end its run `interrupted` instead of with its result).
pub async fn send_or_keep<S>(
    sink: &mut S,
    pending: &mut Option<RunnerFrame>,
    frame: RunnerFrame,
) -> Result<()>
where
    S: futures::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    let text = serde_json::to_string(&frame)?;
    if let Err(e) = sink.send(Message::Text(text.into())).await {
        *pending = Some(frame);
        return Err(e.into());
    }
    Ok(())
}

/// A frame off the socket: `None` for one to skip (ping, pong), an error when it closed.
pub fn parse(
    msg: Option<Result<Message, tokio_tungstenite::tungstenite::Error>>,
) -> Result<Option<ServerFrame>> {
    match msg {
        None => bail!("the server closed the connection"),
        Some(Err(e)) => Err(e.into()),
        Some(Ok(Message::Text(text))) => Ok(Some(
            serde_json::from_str(&text).context("a frame the runner does not understand")?,
        )),
        Some(Ok(Message::Close(_))) => bail!("the server closed the connection"),
        Some(Ok(_)) => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;
    use std::task::{Context as TaskContext, Poll};

    use tokio_tungstenite::tungstenite::Error as WsError;

    use super::*;

    /// A socket that just broke.
    struct Broken;

    impl futures::Sink<Message> for Broken {
        type Error = WsError;
        fn poll_ready(self: Pin<&mut Self>, _: &mut TaskContext<'_>) -> Poll<Result<(), WsError>> {
            Poll::Ready(Err(WsError::ConnectionClosed))
        }
        fn start_send(self: Pin<&mut Self>, _: Message) -> Result<(), WsError> {
            Err(WsError::ConnectionClosed)
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut TaskContext<'_>) -> Poll<Result<(), WsError>> {
            Poll::Ready(Ok(()))
        }
        fn poll_close(self: Pin<&mut Self>, _: &mut TaskContext<'_>) -> Poll<Result<(), WsError>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn a_frame_whose_send_broke_is_kept_for_the_next_connection() {
        let lease = uuid::Uuid::new_v4();
        let frame = RunnerFrame::Started { lease };
        let mut pending = None;
        assert!(
            send_or_keep(&mut Broken, &mut pending, frame)
                .await
                .is_err()
        );
        assert!(matches!(pending, Some(RunnerFrame::Started { lease: l }) if l == lease));

        let (mut ok, _rx) = futures::channel::mpsc::unbounded::<Message>();
        let mut pending = None;
        let frame = RunnerFrame::Started { lease };
        let mut sink = (&mut ok).sink_map_err(|_| WsError::ConnectionClosed);
        assert!(send_or_keep(&mut sink, &mut pending, frame).await.is_ok());
        assert!(pending.is_none());
    }

    #[test]
    fn only_an_http_answer_is_a_refusal() {
        let io = anyhow::Error::from(WsError::ConnectionClosed).context("connecting");
        assert!(!is_refusal(&io));
        let response = http::Response::builder()
            .status(401)
            .body(None)
            .unwrap_or_default();
        let refused = anyhow::Error::from(WsError::Http(Box::new(response))).context("connecting");
        assert!(is_refusal(&refused));
    }
}
