//! A count of repeated denials keeps its last denial's error in words (`DenialStreak::error`), white-box: the record its
//! window, or a `Snapshot`, writes after a refusal storm made more texts than the bounded table holds carries the
//! refusal's words, never `<evicted>`.

use super::*;
use crate::runtime::test_support::core_of;
use crate::scratch::Scratch;
use vike_errors::{ErrorCode, ErrorId, ParamValue, TEXT_SLOTS, TextId};
use vike_execution::testing::{RecordingClient, engine_on};
use vike_journal::{Journal, JournalFileConfig, JournalRecord};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

/// The streak's last error is kept over its first (`KeptError::assign`, the count's own allocation); `TEXT_SLOTS` × 2
/// newer texts drop its text from the table; the record written after them carries its words. Alone in its own process:
/// the flood evicts every text a test beside it holds (`crate::scratch::alone_in_a_process`).
#[test]
fn a_counted_denials_error_keeps_its_words_after_the_text_table_dropped_them() {
    const NAME: &str = "a_counted_denials_error_keeps_its_words_after_the_text_table_dropped_them";
    crate::scratch::alone_in_a_process(module_path!(), NAME, || {
        const WORDS: &str = "BTCUSDT.P";
        let dir = Scratch::reserved("vco-denial-words");
        let config = CoreConfig {
            journal: Some(JournalConfig {
                dir: dir.to_path_buf(),
                file: JournalFileConfig::default(),
                snapshot_every: u64::MAX,
            }),
            journal_fence_waits_out_stalls: true,
            ..CoreConfig::default()
        };
        let mut c = core_of(
            engine_on(Venue::Bybit, "BTCUSDT.P", RecordingClient::<OrderSessions>::default()),
            Vec::new(),
            config,
        );
        let mut streak = DenialStreak {
            mount_index: 0,
            venue: Venue::Bybit,
            symbol: "BTCUSDT.P".into(),
            denial: None,
            repeat: JournalDeniedRepeat {
                mount_id: Default::default(),
                venue: Venue::Bybit,
                symbol: "BTCUSDT.P".into(),
                side: 1,
                count: 2,
                first_ms: 0,
                last_ms: 0,
                order_client_id_session: String::new(),
                reserved_from: 0,
                reserved_to: 0,
                error: None,
            },
            error: None,
            written_ms: 0,
        };
        keep_denial_error(
            &mut streak.error,
            Some(ErrorCode::of(ErrorId(1), [ParamValue::Uint(3)])),
        );
        let code = ErrorCode::of(ErrorId(1), [ParamValue::text(WORDS), ParamValue::Uint(7)]);
        keep_denial_error(&mut streak.error, Some(code));
        c.cold.denial_streaks.push(streak);
        c.cold.denial_range = Some((1, 2, 1 + DENIAL_RANGE));
        for n in 0..TEXT_SLOTS * 2 + 1 {
            let _ = TextId::new(&format!("a newer text {n}"));
        }
        let gone = serde_json::to_string(&vike_errors::code_serde::Bare(&code)).expect("writes");
        assert!(gone.contains("<evicted>"), "the denial's own text is gone: {gone}");
        c.write_denial_streaks(10);
        drop(c);
        let written: Vec<String> =
            Journal::read_all(&dir, &vike_order_sessions::test_support::table())
                .expect("reads")
                .into_iter()
                .filter_map(|r| match r {
                    JournalRecord::DeniedRepeat { repeat, .. } => repeat.error,
                    _ => None,
                })
                .map(|error| {
                    serde_json::to_string(&vike_errors::code_serde::Bare(&error.written()))
                        .expect("writes")
                })
                .collect();
        assert_eq!(
            written,
            [format!(r#"{{"id":1,"params":[{{"text":"{WORDS}"}},{{"uint":7}}]}}"#)]
        );
    });
}
