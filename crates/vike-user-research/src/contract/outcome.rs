//! The outcome: [`StudyOutcome`], the points of its known part ([`StudyPoint`]) and the artifact-name rule.

use vike_analytics::metric_catalog::MetricId;
use vike_model::params::ParamValue;

use super::StudyError;

/// What a study hands back: named numbers, named text artifacts, and the KNOWN PART of its report.
///
/// **Two shapes, because a run listing and a run directory want different things**: the metrics
/// are what a listing row shows without opening anything, the artifacts are the files that land
/// beside the manifest (`per_rule.tsv`, `importance.tsv`, `model.txt`, `report.html`, …).
///
/// Metrics keep EMISSION order, so a study's headline comes first.
///
/// **The known part** (backtesthub protocol 10's unified typed report, the owner's ruling of 2026-12-14): what every
/// report kind has, typed, beside the named numbers (which stay the report's tree, under their author's labels):
/// - the BEST point of what the study searched and its TOP points, best first ([`Self::best`], [`Self::top`]): each a
///   [`StudyPoint`], its params by name (one name list for every point), its metrics by catalog id, its score;
/// - the report's own METRICS by catalog id ([`Self::catalog_metric`], `vike_analytics::metric_catalog::MetricId`),
///   rendered in the catalog's unit as a run result's are;
/// - its NOTES, in the author's words ([`Self::note`]), each crossing as an author's note: an id and its words.
///
/// Every part is optional: a study that fills none is answered as before.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StudyOutcome {
    metrics: Vec<(String, f64)>,
    artifacts: Vec<(String, String)>,
    best: Option<StudyPoint>,
    top: Vec<StudyPoint>,
    catalog_metrics: Vec<(MetricId, f64)>,
    notes: Vec<String>,
}

/// **One point of what a study searched**, for its report's known part ([`StudyOutcome::best`],
/// [`StudyOutcome::top`]): its params by name, its metrics by catalog id, and the score that ranked it. Built by
/// chaining, checked when it is recorded:
///
/// ```
/// use vike_analytics::metric_catalog::MetricId;
/// use vike_user_research::{StudyOutcome, StudyPoint};
///
/// let mut out = StudyOutcome::new();
/// let best = StudyPoint::new().param("fast", 5).param("slow", 20).metric(MetricId::Sharpe, 1.25).score(1.25);
/// out.best(best).unwrap();
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StudyPoint {
    params: Vec<(String, ParamValue)>,
    metrics: Vec<(MetricId, f64)>,
    score: Option<f64>,
}

impl StudyPoint {
    /// A point with no param, no metric and no score.
    pub fn new() -> Self {
        Self::default()
    }

    /// This point's param `name`, `value` (a name given twice is refused when the point is recorded).
    #[must_use]
    pub fn param(mut self, name: &str, value: impl Into<ParamValue>) -> Self {
        self.params.push((name.to_string(), value.into()));
        self
    }

    /// This point's metric `id`, `value` (a non-finite value is accepted, as a named number's is; an id given twice
    /// is refused when the point is recorded).
    #[must_use]
    pub fn metric(mut self, id: MetricId, value: f64) -> Self {
        self.metrics.push((id, value));
        self
    }

    /// The score that ranked this point (higher is better, as a search ranks).
    #[must_use]
    pub fn score(mut self, score: f64) -> Self {
        self.score = Some(score);
        self
    }

    /// Its params, by name, in the order given.
    pub fn params(&self) -> &[(String, ParamValue)] {
        &self.params
    }

    /// Its metrics, by catalog id, in the order given.
    pub fn metrics(&self) -> &[(MetricId, f64)] {
        &self.metrics
    }

    /// Its score, when it was given one.
    pub fn scored(&self) -> Option<f64> {
        self.score
    }

    /// Why this point cannot be recorded beside `axes` (the first recorded point's param names, empty before one):
    /// a param or a metric given twice, or names that are not `axes`.
    fn refusal(&self, axes: Option<Vec<&str>>) -> Option<String> {
        let names: Vec<&str> = self.params.iter().map(|(name, _)| name.as_str()).collect();
        if let Some(twice) = names.iter().enumerate().find(|(i, n)| names[..*i].contains(n)) {
            return Some(format!("a point names its param {:?} twice", twice.1));
        }
        let ids: Vec<MetricId> = self.metrics.iter().map(|(id, _)| *id).collect();
        if let Some(twice) = ids.iter().enumerate().find(|(i, id)| ids[..*i].contains(id)) {
            return Some(format!("a point gives its metric {:?} twice", twice.1.word()));
        }
        match axes {
            Some(axes) if axes != names => Some(format!(
                "a point's params are {names:?}, and the study's first point named {axes:?}: every point names the \
                 same params in the same order"
            )),
            _ => None,
        }
    }
}

impl StudyOutcome {
    /// An empty outcome. A study that legitimately found nothing returns one of these with a
    /// metric saying so — never an `Err`, which means the study could not run.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record one headline number.
    ///
    /// A NON-FINITE value is ACCEPTED: `NaN` is the honest answer for a Sharpe over a fold that
    /// never traded, and `crates/vike-analytics/src/signal_backtest.rs`'s
    /// `neg_sharpe_mini_backtest` deliberately scores a degenerate slice `INFINITY`. Rounding
    /// either to zero would be the `unwrap_or(0.0)` that turns a gap into an observation. A
    /// DUPLICATE name is refused: two rows called `sharpe` make a listing ambiguous.
    pub fn metric(&mut self, name: &str, value: f64) -> Result<(), StudyError> {
        if self.metrics.iter().any(|(n, _)| n == name) {
            return Err(StudyError::Study(format!("duplicate metric {name:?}")));
        }
        self.metrics.push((name.to_string(), value));
        Ok(())
    }

    /// Record one named text artifact. `name` becomes a FILE NAME inside the run directory, so it
    /// is validated as one: non-empty, at most [`MAX_ARTIFACT_NAME`] bytes, `[A-Za-z0-9._-]` only,
    /// not starting with `.`, and not a duplicate — so `../../secrets.env` is refused by the
    /// charset, not something the writer has to defend against.
    ///
    /// ⚠ **TEXT, not bytes**, deliberately: every artifact the design names is text (`.tsv`,
    /// `.json`, `.html`, a LightGBM `save_model` dump), and a `String` is the one shape the Rhai
    /// tier can build. A study that genuinely needs bytes is the condition that reopens this.
    ///
    /// ⚠ **RESERVED names are the WRITER's business, not this type's.**
    /// `crates/vike-runs/src/lib.rs` owns `MANIFEST_FILE` and `REPORT_FILE` at a layer this crate
    /// may not depend on, and restating the literals here would be a second authority. The caller
    /// refuses the collision.
    pub fn artifact(&mut self, name: &str, body: impl Into<String>) -> Result<(), StudyError> {
        if let Err(why) = valid_artifact_name(name) {
            return Err(StudyError::Study(format!("artifact name {name:?}: {why}")));
        }
        if self.artifacts.iter().any(|(n, _)| n == name) {
            return Err(StudyError::Study(format!("duplicate artifact {name:?}")));
        }
        self.artifacts.push((name.to_string(), body.into()));
        Ok(())
    }

    /// The headline numbers, in emission order.
    pub fn metrics(&self) -> &[(String, f64)] {
        &self.metrics
    }

    /// The named artifacts, in emission order.
    pub fn artifacts(&self) -> &[(String, String)] {
        &self.artifacts
    }

    /// One metric by name, or `None`.
    pub fn metric_value(&self, name: &str) -> Option<f64> {
        self.metrics.iter().find(|(n, _)| n == name).map(|(_, v)| *v)
    }

    /// Record the BEST point of what the study searched (its report's known part): one, so a second replaces the
    /// first. Refused as [`StudyPoint`]'s rules refuse.
    pub fn best(&mut self, point: StudyPoint) -> Result<(), StudyError> {
        self.check(&point)?;
        self.best = Some(point);
        Ok(())
    }

    /// Record one of the TOP points of what the study searched, best first (its report's known part). Refused as
    /// [`StudyPoint`]'s rules refuse.
    pub fn top(&mut self, point: StudyPoint) -> Result<(), StudyError> {
        self.check(&point)?;
        self.top.push(point);
        Ok(())
    }

    /// Record one of the report's own metrics by its catalog id (its report's known part), rendered in the catalog's
    /// unit: a table keyed by id, so an id given again replaces its value. A non-finite value is accepted, as
    /// [`Self::metric`]'s is.
    pub fn catalog_metric(&mut self, id: MetricId, value: f64) {
        match self.catalog_metrics.iter_mut().find(|(given, _)| *given == id) {
            Some(given) => given.1 = value,
            None => self.catalog_metrics.push((id, value)),
        }
    }

    /// Record one note, in the author's words (its report's known part).
    pub fn note(&mut self, text: &str) {
        self.notes.push(text.to_string());
    }

    /// The best point, when the study recorded one.
    pub fn best_point(&self) -> Option<&StudyPoint> {
        self.best.as_ref()
    }

    /// The top points, best first.
    pub fn top_points(&self) -> &[StudyPoint] {
        &self.top
    }

    /// The report's own metrics by catalog id, in emission order.
    pub fn catalog_metrics(&self) -> &[(MetricId, f64)] {
        &self.catalog_metrics
    }

    /// The notes, in emission order.
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// `point` checked beside the points already recorded: one name list for all of them.
    fn check(&self, point: &StudyPoint) -> Result<(), StudyError> {
        let first = self.best.iter().chain(&self.top).next();
        let axes = first.map(|first| first.params.iter().map(|(name, _)| name.as_str()).collect());
        match point.refusal(axes) {
            Some(why) => Err(StudyError::Study(why)),
            None => Ok(()),
        }
    }
}

/// The longest artifact name accepted. Long enough for any file the design names and short enough
/// that no filesystem in the deployment set can refuse the path the writer builds from it.
pub const MAX_ARTIFACT_NAME: usize = 64;

/// The artifact-name rule, as a function so it is testable without building an outcome. `Ok(())`
/// or a sentence naming what is wrong.
pub fn valid_artifact_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("must not be empty");
    }
    if name.len() > MAX_ARTIFACT_NAME {
        return Err("longer than MAX_ARTIFACT_NAME bytes");
    }
    if name.starts_with('.') {
        return Err("must not start with a dot (that is a hidden file, and `..` is a traversal)");
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) {
        return Err("must match [A-Za-z0-9._-] — it becomes a file name in the run directory");
    }
    Ok(())
}
