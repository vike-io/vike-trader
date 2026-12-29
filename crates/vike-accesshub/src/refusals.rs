//! The door's catalog: why it does not start. Each is one line in the journal and exit 78 (`EX_CONFIG`): a restart
//! meets the same rows again, so the unit does not retry.

vike_errors::error_enum! {
    /// Why the door does not start. A PUBLIC address (`vike_hub_protocol::bind::bind_exposure` answers `Public`) opens
    /// only with TLS, a closed fence and pass keys (decision 0320); a loopback one needs none of the three.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalAccesshubStart with ids RefusalAccesshubStartId {
        /// The address row resolves to nothing this box can bind.
        Unresolvable { addr: String } => "accesshub.start.unresolvable":
            "config.accesshub_addr = {addr} names no address this box can bind",
        /// A public address without the TLS row.
        PublicWithoutTls { addr: String } => "accesshub.start.public_without_tls":
            "config.accesshub_addr = {addr} is reachable from other hosts, and the door speaks plain HTTP only on \
             loopback: set config.accesshub_tls_cert",
        /// A public address while the fence is not closed (off, absent or undeclared), whatever
        /// `flags.fence_required` says.
        PublicWithoutFence { addr: String } => "accesshub.start.public_without_fence":
            "config.accesshub_addr = {addr} is reachable from other hosts, and the door opens there only fenced: add \
             accesshub to config.daemon_fence on a box whose kernel closes the fence",
        /// A public address while the pass check holds no key: every request would be refused anyway.
        PublicWithoutPassKeys { addr: String } => "accesshub.start.public_without_pass_keys":
            "config.accesshub_addr = {addr} is reachable from other hosts, and the door holds no key to check a \
             pass with",
        /// The client CA row without the certificate row: a client certificate is asked for only over TLS.
        TlsIncomplete => "accesshub.start.tls_incomplete":
            "config.accesshub_tls_client_ca is set and config.accesshub_tls_cert is not: the door asks a client for \
             a certificate only over TLS",
        /// The TLS files did not load: the file and the reader's or rustls's words.
        Tls { why: String } => "accesshub.start.tls":
            "the door's TLS files did not load: {why}. config.accesshub_tls_cert is ONE PEM file holding the \
             certificate chain, then its private key",
        /// The listener did not bind.
        Bind { addr: String, why: String } => "accesshub.start.bind":
            "the door could not bind {addr}: {why}",
        /// This box holds no `server/accesshub` device key, so the door could not dial the research hubs.
        NoDeviceKey => "accesshub.start.no_device_key":
            "this box holds no device_key row for server/accesshub, the device the door dials the research hubs as",
    }
}

vike_errors::error_enum! {
    /// Why the page's door (`/v1/ws`, `crate::ws`) ended a request without the hub's answer: each ends that request as
    /// the hubs' refusal frame, and the connection goes on; `PerUser` alone closes the connection.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalWs with ids RefusalWsId {
        /// The connection already has `most` requests waiting on an answer.
        Busy { most: usize } => outcome NotNow, "accesshub.ws.busy":
            "this connection has {most} requests waiting on an answer: ask again once one is answered",
        /// The pass's user already holds `most` live connections: this one is closed with the id as its reason.
        PerUser { most: usize } => outcome NotNow, "accesshub.ws.per_user":
            "this user holds {most} connections to /v1/ws already: close one and connect again",
        /// The hub was not reached, or gave no answer the door could read.
        HubFailed { hub: &'static str, why: String } => "accesshub.ws.hub_failed":
            "the {hub} gave this request no answer the door could read: {why}",
        /// The hub answered in binary (a request that asked for `columns`, or `KeptRowsOfVenues`): the page reads JSON.
        BinaryReply { verb: &'static str } => "accesshub.ws.binary_reply":
            "{verb} was answered in binary, and /v1/ws carries JSON alone: ask for it without `columns`",
    }
}

vike_errors::error_enum! {
    /// Why the door refused a step of a PC's device registration (`/v1/device/*`, `crate::device`; the research-cloud
    /// plan's row 11.3). Each is answered as JSON: RFC 6749's `error` word (`vike_hub_protocol::device::error`) and this
    /// line as its `error_description`, which a page or a terminal shows.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalDevice with ids RefusalDeviceId {
        /// No `config.accesshub_device_page` row: this door registers no device.
        Off => "accesshub.device.off":
            "this door takes no device registration (it has no config.accesshub_device_page row)",
        /// A body that is not the request, or a key, a device name or a proof that is none.
        Request { why: String } => "accesshub.device.request": "the registration request is refused: {why}",
        /// Too many registrations wait at once.
        Busy { most: usize } => outcome NotNow, "accesshub.device.busy":
            "{most} registrations wait to be confirmed already: ask again shortly",
        /// Not confirmed yet.
        Pending => outcome NotNow, "accesshub.device.pending":
            "the registration is not confirmed yet: ask again after the interval",
        /// The code expired before it was confirmed.
        Expired => "accesshub.device.expired":
            "this registration's code expired before it was confirmed: start again with vike-trader connect",
        /// No registration has this device code.
        UnknownDeviceCode => "accesshub.device.unknown_device_code": "no registration has this device code",
        /// The confirming pass was refused: `id` is the pass rule's id.
        Pass { id: String } => "accesshub.device.pass": "the confirming pass was refused ({id})",
        /// No registration waits under this code.
        UnknownUserCode => "accesshub.device.unknown_user_code":
            "no registration waits under this code: check the code, or start again with vike-trader connect",
        /// The pass's device key is not the one this code registers.
        DeviceMismatch => "accesshub.device.device_mismatch":
            "this code registers another device key than the one the pass names",
        /// The code was confirmed already.
        AlreadyConfirmed => "accesshub.device.already_confirmed": "this code was confirmed already",
        /// The device key was revoked at this door: a revoked key is never registered again.
        Revoked { key_id: String } => "accesshub.device.revoked":
            "the device key {key_id} was revoked at this door and is never registered again: this PC needs a NEW \
             device key before it registers",
        /// The registration could not be written to the door's own file.
        Record { why: String } => "accesshub.device.record": "the door could not record the registration: {why}",
    }
}

vike_errors::error_enum! {
    /// Why the door ended a PC's tunnel at its handshake (`/v1/tunnel/<hub>`, `crate::tunnel`; row 11.3), after the
    /// device was admitted: the line is the `AuthDenied` reason the dialling program shows.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalTunnel with ids RefusalTunnelId {
        /// The user already holds `most` tunnels through this door.
        PerUser { most: usize } => outcome NotNow, "accesshub.tunnel.per_user":
            "this user holds {most} connections through this door already: end one and ask again",
        /// The hub behind the door greeted otherwise than the door told the device: it changed (a restart, an upgrade).
        HubChanged { hub: &'static str } => outcome NotNow, "accesshub.tunnel.hub_changed":
            "the {hub} behind this door changed since it greeted this connection: connect again",
        /// The door did not reach the hub for this connection.
        HubUnreached { hub: &'static str, why: String } => outcome NotNow, "accesshub.tunnel.hub_unreached":
            "the door could not reach the {hub} for this connection: {why}",
    }
}
