# Vendored cTrader Open API protobuf schema

Source: https://github.com/spotware/openapi-proto-messages
Pinned commit: `3fd8bddfbe0cfc2ecfda079623dc4e498af11e66` (fetched 2026-07-14 via
`git clone --depth 1`).

Files vendored verbatim (no edits):

- `OpenApiCommonMessages.proto` — the transport envelope (`ProtoMessage`, `ProtoErrorRes`,
  `ProtoHeartbeatEvent`).
- `OpenApiCommonModelMessages.proto` — a transitive dependency: `OpenApiCommonMessages.proto`
  imports it (`ProtoPayloadType`, `ProtoErrorCode`), so the include path of
  `crates/bridges/ctrader/protogen/src/main.rs`'s `compile_protos` must resolve it.
- `OpenApiModelMessages.proto` — domain model enums/messages (symbols, orders, positions,
  trader, etc).
- `OpenApiMessages.proto` — the Open API v2 request/response/event messages
  (`ProtoOAApplicationAuthReq`, `ProtoOANewOrderReq`, `ProtoOASpotEvent`, ...), imports
  `OpenApiModelMessages.proto`.

All four files declare `syntax = "proto2"` and no `package`. In `OpenApiCommonMessages.proto`,
`ProtoErrorRes` and `ProtoHeartbeatEvent` give `payloadType` a proto2 default from the
`ProtoPayloadType` enum (`[default = ERROR_RES]`, `[default = HEARTBEAT_EVENT]`); prost-build
compiles proto2 as is, so this is expected, not an error to "fix".

Do not hand-edit these files. If the upstream schema changes, re-clone and re-copy, update the
pinned commit SHA above, and regenerate the committed bindings
(`crates/bridges/ctrader/src/generated/openapi.rs`) with `crates/bridges/ctrader/protogen` (its
`//!` gives the command); `.github/workflows/ctrader-proto.yml` fails a PR whose bindings differ.
