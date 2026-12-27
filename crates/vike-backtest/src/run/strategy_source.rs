//! A strategy file's text as a door read it, and what a run takes from it: its sha256 and its
//! header's backtest words. `ProfileStrategy::read_file` reads the file; a door holding the text itself
//! (a Studio editor buffer) builds one with [`StrategySource::of`].
//!
//! Every copy of a source (a search point's, a walk-forward window's) SHARES its text and, for a `.rhai` file, its
//! parse ([`StrategySource::rhai_ast`]): a search parses the script once per worker thread, whatever its points.

use std::sync::{Arc, Mutex, PoisonError};
use std::thread::ThreadId;

use vike_rhai::RhaiStrategyAst;
use vike_strategy::file::scan::StrategyFileLanguage;
use vike_strategy::file::{ParamType, StrategyFileFill, StrategyFileHeader, StrategyFileRunsOn};

/// Each thread's parse of a `.rhai` text ([`StrategySource::rhai_ast`]). Named for clippy's `type_complexity`.
type RhaiParses = Mutex<Vec<(ThreadId, Result<RhaiStrategyAst, String>)>>;

/// A strategy file as read: its text, the sha256 of that text (the hash a result records,
/// `strategy_sha256`) and what its header declares for the backtest.
#[derive(Debug, Clone)]
pub struct StrategySource {
    /// Shared by every copy of this source: a search point's profile copies no text.
    pub text: Arc<str>,
    /// The lowercase hex sha256 of [`Self::text`]'s bytes (`vike_hub_protocol::hash::sha256_hex`, the
    /// hash the folder scan lists the file under).
    pub sha256: String,
    /// The header's `[strategy] quotes_maker`: the law a tagged plain limit fills by when the
    /// profile states no `[exchange.quotes]`. `false` for a text with no header.
    pub quotes_maker: bool,
    /// The header's `[strategy] fill = "close"`: a market order placed on a bar fills at that bar's
    /// close (`vike_model::InBarRules::fill_at_close`). `false` for `next_open` and for a text
    /// with no header.
    pub fill_at_close: bool,
    /// Whether the header says `runs_on = "backtest"`: the one file a run serves its inputs' whole
    /// series (`vike_simulator::StrategyEngineConfig::input_whole`, decision 0271's amendment of
    /// 2026-11-14), since it never mounts on paper or live. `false` for a text with no header.
    pub backtest_only: bool,
    /// The numbered SDK the file's artifact was built against (decision 0296), set by the door that
    /// loaded the artifact (the sandboxed child, from the artifact's path): what a result records as
    /// `strategy_sdk`. `None` for a `.rhai` file, a text no artifact was loaded for, and a build
    /// against a development tree.
    pub sdk: Option<u32>,
    /// The header's `[params.size]` of `type = "size"`: `None` where it declares none (or there is no header that
    /// parses: a `size` of another type is refused), `Some(default)` where it does, `default` its `default` value
    /// if it states one. What an entry stating no size takes when the run's
    /// `size` is not set ([`crate::run::profile::ProfileStrategy::trade_size`]).
    pub size_param: Option<Option<vike_model::params::ParamValue>>,
    /// The header the params were judged by (`crate::run::profile::ProfileStrategy::accept_text`), shared by every
    /// copy: what a search judges its `[paramscan]` axes by. `None` for a text with no header (it declares nothing).
    pub(crate) header: Option<Arc<StrategyFileHeader>>,
    /// [`Self::text`] parsed as a `.rhai` script, once per thread that builds a strategy from it ([`Self::rhai_ast`]).
    rhai: Arc<RhaiParses>,
}

impl StrategySource {
    /// The source of a file's `text`, written in `language`, and its parsed header, or the header's own
    /// reason it is listed broken (`StrategyFileHeader::parse_file`: a `.rhai` file may not pin an SDK):
    /// what a door reading a profile's file holds it to.
    pub fn read(
        text: String,
        language: StrategyFileLanguage,
    ) -> Result<(Self, StrategyFileHeader), String> {
        let header = StrategyFileHeader::parse_file(&text, language)?;
        Ok((Self::hashed(text, Some(&header)), header))
    }

    /// The source of a text a door holds rather than reads (a Studio editor buffer): hashed, and
    /// its header read where it has one (a text without one declares nothing).
    pub fn of(text: String) -> Self {
        let header = StrategyFileHeader::parse(&text).ok();
        Self::hashed(text, header.as_ref())
    }

    fn hashed(text: String, header: Option<&StrategyFileHeader>) -> Self {
        let sha256 = vike_hub_protocol::hash::sha256_hex(text.as_bytes());
        let quotes_maker = header.is_some_and(|h| h.strategy.quotes_maker);
        let fill_at_close = header.is_some_and(|h| h.strategy.fill == StrategyFileFill::Close);
        let backtest_only =
            header.is_some_and(|h| h.strategy.runs_on == StrategyFileRunsOn::Backtest);
        let size_param = header
            .and_then(|h| h.param("size"))
            .filter(|p| p.r#type == ParamType::Size)
            .map(|p| p.default.clone());
        StrategySource {
            text: text.into(),
            sha256,
            quotes_maker,
            fill_at_close,
            backtest_only,
            sdk: None,
            size_param,
            header: header.cloned().map(Arc::new),
            rhai: Arc::default(),
        }
    }

    /// [`Self::text`] parsed as a `.rhai` script (`vike_rhai::RhaiStrategyAst::parse`), ONCE per thread for every copy
    /// of this source, or the parse's refusal in the words a compile of the text gives. A parse holds no `param()`
    /// value, so every strategy built from it is the one its text compiles to.
    ///
    /// ⚠ Per THREAD, never one parse for a search's workers: a strategy running an AST bumps refcounts inside it on
    /// every bar (each string literal it evaluates, and the AST's functions on each hook call), so workers sharing one
    /// AST contend on those counters. MEASURED on the latency box (a 9-point `1m` search on 4 workers): one shared parse ran
    /// slower than a parse per point; a parse per worker keeps the saving.
    pub(crate) fn rhai_ast(&self) -> Result<RhaiStrategyAst, String> {
        let me = std::thread::current().id();
        let held = |parses: &[(ThreadId, Result<RhaiStrategyAst, String>)]| {
            parses.iter().find(|(thread, _)| *thread == me).map(|(_, parse)| parse.clone())
        };
        if let Some(parse) = held(&self.rhai.lock().unwrap_or_else(PoisonError::into_inner)) {
            return parse;
        }
        let parse = RhaiStrategyAst::parse(&self.text).map_err(|e| e.to_string());
        self.rhai.lock().unwrap_or_else(PoisonError::into_inner).push((me, parse.clone()));
        parse
    }
}
