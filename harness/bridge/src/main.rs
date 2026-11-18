#![forbid(unsafe_code)]

use openchums_protocol::*;
use std::io::{self, ErrorKind, Read, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    if std::env::args_os().skip(1).ne(["--stdio"]) {
        eprintln!("Expected --stdio.");
        return ExitCode::FAILURE;
    }
    match serve(io::stdin().lock(), io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("Engine bridge connection closed after a protocol or I/O error.");
            ExitCode::FAILURE
        }
    }
}

fn serve(mut input: impl Read, mut output: impl Write) -> io::Result<()> {
    loop {
        let mut header = [0; 4];
        // Clean EOF is valid only between frames. read_exact handles interrupted system calls.
        match input.read(&mut header[..1]) {
            Ok(0) => return Ok(()),
            Ok(_) => (),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
        input.read_exact(&mut header[1..])?;
        let length = bridge_body_length(header).map_err(io::Error::other)?;
        let mut bytes = vec![0; length];
        input.read_exact(&mut bytes)?;
        let request = BridgeFrame::<BridgeCommand>::decode(header, &bytes).map_err(io::Error::other)?;
        let reply = BridgeFrame {
            version: BridgeVersion,
            request_id: request.request_id,
            body: dispatch(request.body),
        };
        output.write_all(&reply.encode().map_err(io::Error::other)?)?;
        output.flush()?;
    }
}

fn dispatch(request: BridgeCommand) -> BridgeReply {
    match request {
        BridgeCommand::Capabilities {} => BridgeReply::Capabilities {
            capabilities: signed_out_capabilities(),
        },
        BridgeCommand::Start { .. } => BridgeReply::Error {
            error: ErrorEnvelope::blocked(
                BlockedReason::AuthRequired,
                "Sign in to ChatGPT through OpenChums to start a session.",
            )
            .expect("static error"),
        },
        BridgeCommand::Send { .. }
        | BridgeCommand::Interrupt { .. }
        | BridgeCommand::Answer { .. }
        | BridgeCommand::Close { .. } => BridgeReply::Error {
            error: ErrorEnvelope::new(ErrorCode::NotFound, "Engine session is unavailable.")
                .expect("static error"),
        },
    }
}

fn signed_out_capabilities() -> EngineCapabilities {
    EngineCapabilities {
        engine: NonEmpty::new("codex").expect("static engine name"),
        protocol_version: PositiveInt::new(ENGINE_PROTOCOL_VERSION).expect("static protocol version"),
        auth: EngineAuth {
            method: AuthMethod::Chatgpt,
            state: AuthState::SignedOut,
        },
        models: Vec::new(),
        cache: EngineCacheCapabilities {
            prompt_cache_key: Support::Unverified,
            explicit_breakpoints: Support::Unverified,
            retention: Support::Unverified,
            appended_effort_update: Support::Unverified,
        },
        usage_metrics: UsageMetrics {
            input_tokens: false,
            cached_input_tokens: false,
            cache_write_tokens: false,
            output_tokens: false,
            reasoning_tokens: false,
            quota: false,
        },
        sandbox: SandboxCapabilities {
            workers_enforced: false,
            detail: "Worker enforcement has not been established.".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_flushes_reply_before_reading_the_next_frame() {
        use std::{cell::Cell, io::Cursor};
        struct Reader<'a>(Cursor<Vec<u8>>, &'a Cell<bool>);
        impl Read for Reader<'_> {
            fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
                if self.0.position() as usize == self.0.get_ref().len() {
                    assert!(self.1.get(), "the daemon is waiting for its reply");
                }
                self.0.read(dst)
            }
        }
        struct Writer<'a>(&'a Cell<bool>);
        impl Write for Writer<'_> {
            fn write(&mut self, src: &[u8]) -> io::Result<usize> {
                Ok(src.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                self.0.set(true);
                Ok(())
            }
        }
        let flushed = Cell::new(false);
        let frame = BridgeFrame {
            version: BridgeVersion,
            request_id: PositiveInt::new(1).unwrap(),
            body: BridgeCommand::Capabilities {},
        }
        .encode()
        .unwrap();
        serve(Reader(Cursor::new(frame), &flushed), Writer(&flushed)).unwrap();
    }

    #[test]
    fn oversized_header_fails_before_reading_body() {
        struct Header(io::Cursor<[u8; 4]>);
        impl Read for Header {
            fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
                assert!(self.0.position() < 4, "attempted to read oversized body");
                self.0.read(dst)
            }
        }
        let header = (MAX_BRIDGE_BODY as u32 + 1).to_be_bytes();
        assert!(serve(Header(io::Cursor::new(header)), io::sink()).is_err());
    }
}
