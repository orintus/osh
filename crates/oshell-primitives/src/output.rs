use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
};

use oshell_protocol::{
    OutputCapture, PrimitiveContext, PrimitiveError, PrimitiveInvocation, PrimitiveOutput,
};
use serde_json::json;

pub fn execute(
    context: &PrimitiveContext,
    invocation: &PrimitiveInvocation,
) -> Result<PrimitiveOutput, PrimitiveError> {
    let (artifact_id, offset, max_bytes) = match invocation {
        PrimitiveInvocation::OutputRead {
            artifact_id,
            offset,
            max_bytes,
        } => (artifact_id, *offset, *max_bytes),
        PrimitiveInvocation::OutputTail {
            artifact_id,
            max_bytes,
        } => (artifact_id, u64::MAX, *max_bytes),
        _ => {
            return Err(PrimitiveError::new(
                "invalid_primitive",
                "output reader received a different primitive",
            ));
        }
    };
    if artifact_id.contains(['/', '\\']) || artifact_id.contains("..") {
        return Err(PrimitiveError::new(
            "invalid_artifact_id",
            "artifact id must be opaque and must not contain path components",
        ));
    }
    let limit = max_bytes
        .unwrap_or(context.output_limit_bytes)
        .min(context.output_limit_bytes);
    let path = context.artifact_dir.join(artifact_id);
    let mut file = File::open(&path).map_err(|error| {
        PrimitiveError::new(
            "artifact_not_found",
            format!("failed to open artifact `{artifact_id}`: {error}"),
        )
    })?;
    let total_bytes = file
        .metadata()
        .map_err(|error| PrimitiveError::new("artifact_error", error.to_string()))?
        .len();
    let start = if offset == u64::MAX {
        total_bytes.saturating_sub(limit as u64)
    } else {
        offset.min(total_bytes)
    };
    file.seek(SeekFrom::Start(start))
        .map_err(|error| PrimitiveError::new("artifact_error", error.to_string()))?;
    let mut bytes = vec![0_u8; limit];
    let count = file
        .read(&mut bytes)
        .map_err(|error| PrimitiveError::new("artifact_error", error.to_string()))?;
    bytes.truncate(count);
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let truncated = start.saturating_add(count as u64) < total_bytes;
    Ok(PrimitiveOutput {
        data: json!({
            "artifact_id": artifact_id,
            "offset": start,
            "bytes_read": count,
            "total_bytes": total_bytes,
            "text": text,
            "truncated": truncated
        }),
        stdout: OutputCapture {
            text: text.clone(),
            bytes: count as u64,
            truncated,
            artifact: None,
        },
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use oshell_protocol::{PrimitiveContext, PrimitiveInvocation};

    use super::execute;

    #[test]
    fn reads_artifact_ranges_and_tails() {
        let directory = std::env::temp_dir().join(format!(
            "oshell-output-read-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).expect("artifact directory");
        std::fs::File::create(directory.join("sample.out"))
            .expect("artifact file")
            .write_all(b"0123456789")
            .expect("write artifact");
        let context = PrimitiveContext {
            cwd: directory.clone(),
            workspace_root: None,
            artifact_dir: directory.clone(),
            output_limit_bytes: 4,
        };

        let read = execute(
            &context,
            &PrimitiveInvocation::OutputRead {
                artifact_id: "sample.out".to_owned(),
                offset: 2,
                max_bytes: None,
            },
        )
        .expect("read artifact");
        assert_eq!(read.stdout.text, "2345");

        let tail = execute(
            &context,
            &PrimitiveInvocation::OutputTail {
                artifact_id: "sample.out".to_owned(),
                max_bytes: None,
            },
        )
        .expect("tail artifact");
        assert_eq!(tail.stdout.text, "6789");
        let _ = std::fs::remove_dir_all(directory);
    }
}
