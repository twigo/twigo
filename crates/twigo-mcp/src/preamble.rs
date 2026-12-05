use std::io;

use serde::Deserialize;
use serde_json::error::Category;
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::client::{ClientText, InvalidClient};

/// The most bytes a preamble's line holds before its newline; a line of a
/// longest id and a session of 20 digits is 108.
const MAX_LINE: usize = 128;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preamble {
    client: String,
    session: u64,
}

/// What a connection's first line names: the agent, and the `twigo mcp`
/// process it came from, which every connection of that process carries.
#[derive(Debug, PartialEq, Eq)]
pub struct Named {
    pub client: ClientText,
    pub session: u64,
}

/// Why a connection's first line is no preamble. Its text never quotes the
/// line, which a process of the user's wrote.
#[derive(Debug, thiserror::Error)]
pub enum PreambleError {
    #[error("closed before the line ended")]
    Closed,
    #[error("no newline within {MAX_LINE} bytes")]
    TooLong,
    #[error("could not be read: {0}")]
    Read(io::Error),
    #[error("is not a preamble ({0:?})")]
    Malformed(Category),
    #[error(transparent)]
    Client(#[from] InvalidClient),
}

/// The line that names `client` and `session` to the app, newline included.
/// The id's alphabet needs no escaping.
pub fn line(client: &ClientText, session: u64) -> String {
    format!("{{\"client\":\"{client}\",\"session\":{session}}}\n")
}

/// Reads the line and no byte after it, which belongs to the stream that is
/// handed on.
pub async fn read(stream: &mut (impl AsyncRead + Unpin)) -> Result<Named, PreambleError> {
    let mut line = Vec::with_capacity(MAX_LINE);
    loop {
        let byte = match stream.read_u8().await {
            Ok(byte) => byte,
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                return Err(PreambleError::Closed);
            }
            Err(error) => return Err(PreambleError::Read(error)),
        };
        if byte == b'\n' {
            break;
        }
        if line.len() == MAX_LINE {
            return Err(PreambleError::TooLong);
        }
        line.push(byte);
    }
    let preamble: Preamble = serde_json::from_slice(&line)
        .map_err(|error| PreambleError::Malformed(error.classify()))?;
    Ok(Named {
        client: preamble.client.parse()?,
        session: preamble.session,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn read_bytes(bytes: &[u8]) -> Result<Named, PreambleError> {
        read(&mut &*bytes).await
    }

    #[tokio::test]
    async fn a_line_reads_back_to_its_id_and_session() {
        let client: ClientText = "k3j9x".parse().unwrap();
        let session = (1 << 53) - 1;
        assert_eq!(
            read_bytes(line(&client, session).as_bytes()).await.unwrap(),
            Named { client, session }
        );
    }

    #[tokio::test]
    async fn the_bytes_after_the_line_are_left_unread() {
        let mut bytes: &[u8] = b"{\"client\":\"a\",\"session\":1}\n{\"jsonrpc\":\"2.0\"}\n";
        read(&mut bytes).await.unwrap();
        assert_eq!(bytes, b"{\"jsonrpc\":\"2.0\"}\n");
    }

    #[tokio::test]
    async fn a_connection_that_ends_or_runs_on_without_a_newline_is_refused() {
        assert!(matches!(read_bytes(b"").await, Err(PreambleError::Closed)));
        assert!(matches!(
            read_bytes(b"{\"client\":\"a\",\"session\":1}").await,
            Err(PreambleError::Closed)
        ));
        let run_on = vec![b' '; MAX_LINE + 1];
        assert!(matches!(
            read_bytes(&run_on).await,
            Err(PreambleError::TooLong)
        ));
    }

    #[tokio::test]
    async fn a_line_that_is_no_preamble_is_refused() {
        for line in [
            &b"client\n"[..],
            b"{\"client\":5,\"session\":1}\n",
            b"{}\n",
            b"{\"client\":\"a\"}\n",
            b"{\"session\":1}\n",
            b"{\"client\":\"a\",\"session\":\"1\"}\n",
            b"{\"client\":\"a\",\"session\":-1}\n",
            b"{\"client\":\"a\",\"session\":1,\"x\":1}\n",
        ] {
            assert!(
                matches!(read_bytes(line).await, Err(PreambleError::Malformed(_))),
                "{line:?}"
            );
        }
    }

    #[tokio::test]
    async fn an_id_that_is_no_id_is_refused() {
        for id in ["", "A", "a-b", &"a".repeat(65)] {
            let line = format!("{{\"client\":\"{id}\",\"session\":1}}\n");
            assert!(
                matches!(
                    read_bytes(line.as_bytes()).await,
                    Err(PreambleError::Client(_))
                ),
                "{id:?}"
            );
        }
    }
}
