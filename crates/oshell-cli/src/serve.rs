use std::path::Path;

use oshell_engine::Engine;
use oshell_primitives::NativePrimitiveRunner;
use oshell_protocol::{ExecutionFailure, ServeRequest, ServeResponse, SessionPolicy};
use oshell_runtime::NativeProcessRunner;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, BufWriter};

use crate::{error::CliError, session::create_session};

pub async fn serve_stdio(cwd: &Path, policy: SessionPolicy) -> Result<(), CliError> {
    let mut session = create_session("stdio", cwd, policy)?;
    let runner = NativeProcessRunner;
    let primitives = NativePrimitiveRunner;
    let engine = Engine::new(&runner).with_primitives(&primitives);
    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();
    let mut output = BufWriter::new(stdout);

    while let Some(line) = lines.next_line().await.map_err(CliError::Input)? {
        if line.trim().is_empty() {
            continue;
        }

        let response = match serde_json::from_str::<ServeRequest>(&line) {
            Ok(request) => ServeResponse::result(
                request.id,
                engine.execute(&mut session, &request.request).await,
            ),
            Err(error) => ServeResponse::error(
                None,
                ExecutionFailure::new("invalid_request", error.to_string())
                    .with_hint("send one JSON object per line with `id` and `request`"),
            ),
        };

        let encoded = serde_json::to_vec(&response)?;
        output.write_all(&encoded).await.map_err(CliError::Output)?;
        output.write_all(b"\n").await.map_err(CliError::Output)?;
        output.flush().await.map_err(CliError::Output)?;
    }

    Ok(())
}
