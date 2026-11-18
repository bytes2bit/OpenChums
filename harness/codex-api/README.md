# Codex API extraction

This portion of the pinned Rust transport parses subscription rate limits. `parse_all_rate_limits` reads default and named primary/secondary header families. `parse_rate_limit_event` decodes the corresponding ChatGPT stream event. Reset timestamps are Unix **seconds**. An empty header set yields a default family record with unavailable windows. Consumers must check the window fields before reporting usage or scheduling a retry (SC-31).

The crate uses `http` for typed header parsing and `serde`/`serde_json` for the subscription event. It has no OpenChums workspace dependency. The five extracted upstream regression tests run with the standard assertion macro. The stream test checks missing windows, normalization, event filtering and reset units. Run `cargo test --locked --manifest-path harness/Cargo.toml` from the repository root.
