// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#![forbid(unsafe_code)]

//! The device's web page: our own small HTTP server on `std::net`, the same code on
//! the host and on the board.

pub mod activity;
pub mod assets;
pub mod backend;
pub mod chunks;
pub mod device;
pub mod dns;
#[cfg(any(test, feature = "fake"))]
pub mod fake;
pub mod gate;
pub mod guard;
pub mod html;
pub mod http;
pub mod pages;
pub mod routes;
pub mod server;
pub mod service;

pub use activity::Activity;
pub use backend::{
    BackendError, CardSpace, ChangeLine, ChangeValue, EditOutcome, JoinProgress, KeyCheck,
    KeyCheckResult, Linked, ListPage, MemoFilter, MemoOrg, MemoResult, MemoTx, NetworkMode,
    NextReminder, OpenError, OrgDone, OrgFailure, OrgFailureClass, OrgStatus, QuestionLine,
    RecordingBody, RowMark, RowOrg, SettingsView, Status, Transcript, TxStatus, WebBackend,
};
pub use chunks::{ChunkCounts, ChunkPool, Pooled};
#[cfg(any(test, feature = "fake"))]
pub use fake::FakeBackend;
pub use guard::{may_change, parse_id, recording_target, RecordingAction, Site};
pub use html::Html;
pub use http::{
    is_upload, Body, Form, Method, Producer, Ranged, ReadAt, Reject, Request, Response, StatusCode,
};
pub use pages::Notice;
pub use routes::respond;
pub use server::{
    serve, serve_with, std_spawn, Connection, Head, Job, Options, Role, ServerHandle, SlowWait,
    Stats, StopError, STACK_SIZE,
};
pub use service::{start, start_with, Chunk, Chunks, Service};
