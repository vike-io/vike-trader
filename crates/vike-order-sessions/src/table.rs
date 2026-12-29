//! The table itself (the crate's doc): its rows and foreign ids, the text half, and both faces' implementations.
//! ⚠ Every path in this file is `vike_model::`, never `crate::`: vike-model's own unit tests compile this file inside
//! vike-model (its `order_sessions_table` module, under `extern crate self as vike_model`), so the one table serves the
//! tests of the crate it implements the faces of.

use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock};

use vike_model::orders::client_id::origin::{MAX_ORIGIN_LEN, origin_of_order_client_id};
use vike_model::orders::client_id::{
    FOREIGN_SESSION, FULL_U_WIDTH, OrderClientId, OrderClientIdIntent, OrderClientIdReading,
    OrderClientIdSource, OrderIdExternal, OrderIdKey, OrderIdKeyParts, OrderIdRowLabels,
    OrderIdShape, OrderIdSpace, OrderIdSuffix, OrderSessionsNew, OrderSessionsRead,
    OrderSessionsRender, order_client_id_minted_by, pack_tag, parse_order_client_id, reads_v1,
};

/// One session row: the text before the number and the number's form.
#[derive(Debug)]
struct SessionRow {
    prefix: Box<str>,
    form: u8,
    /// A v2 row's labels ([`OrderSessionsRender::row_labels`]), read once where the row is added; `None` for any other.
    labels: Option<OrderIdRowLabels>,
    /// Whose ids the row holds ([`RowOwner`]), read once where the row is added.
    owner: RowOwner,
}

/// **Whose ids a session row holds**, decoded once from its prefix where the row is added: what
/// [`OrderSessionsRender::minted_by`] and [`OrderSessionsRender::in_space`] compare a session's [`OrderIdSpace`] with.
#[derive(Debug, Clone, Copy)]
enum RowOwner {
    /// A v1 session's ids (`[<tag>V]<8 hex>` and a decimal): that session.
    V1(OrderIdSpace),
    /// v2 ids (`[<tag>W]<src><strat>[<acct>]` and `U`): their instance tag packed (0 untagged), and their source.
    V2 { tag: u32, src: OrderClientIdSource },
    /// Neither: the foreign row, an arm row (`<session>a`), a refusal row (`<session>r`), a prefix no mint writes.
    Other,
}

impl RowOwner {
    /// The owner of a row of `prefix` in `form`, whose v2 labels and tag (`labels`) were read already.
    fn of_row(prefix: &str, form: u8, labels: Option<(OrderIdRowLabels, u32)>) -> RowOwner {
        match (labels, OrderIdSpace::of(prefix)) {
            // no wider than base36's widest: a lease may declare any form
            (Some((labels, tag)), _) if form <= FULL_U_WIDTH => {
                RowOwner::V2 { tag, src: labels.src }
            }
            (None, Some(session)) if form == 0 && !session.is_v2() => RowOwner::V1(session),
            _ => RowOwner::Other,
        }
    }
}

/// The labels of a row of `prefix` in `form`, and its instance tag packed (0 untagged): an id of the row read whole,
/// its `U` zeros and an intent after it (no label lies in either), as `OrderClientIdStem::given` reads a stem. `None`
/// for a row of a canonical decimal (v1, arm, refusal) and for a prefix no v2 id starts with.
fn row_labels_of_prefix(prefix: &str, form: u8) -> Option<(OrderIdRowLabels, u32)> {
    if form == 0 {
        return None;
    }
    let mut id = String::with_capacity(prefix.len() + usize::from(form) + 2);
    id.push_str(prefix);
    id.extend(std::iter::repeat_n('0', usize::from(form)));
    id.push_str(OrderClientIdIntent::OpenLong.code());
    match parse_order_client_id(&id)? {
        OrderClientIdReading::V2(p) => Some((
            OrderIdRowLabels { src: p.src, strat: p.strat, account: p.account },
            pack_tag(p.origin.unwrap_or_default().as_bytes()),
        )),
        OrderClientIdReading::V1 { .. } => None,
    }
}

/// The table's rows and its foreign ids, and their indexes by text.
#[derive(Debug, Default)]
struct Tables {
    /// Row 0 is [`FOREIGN_SESSION`]'s, holding no prefix.
    rows: Vec<SessionRow>,
    /// Each prefix's rows, one per form it was seen in (nearly always one).
    by_prefix: HashMap<Box<str>, Vec<(u8, u32)>>,
    /// A foreign id's text at its number.
    foreign: Vec<OrderClientId>,
    by_foreign: HashMap<OrderClientId, u64>,
    /// The sessions not of the generator's shape, each at its number ([`OrderSessionsRender::session_off_shape`]).
    off_shape: Vec<Box<str>>,
}

/// **The session table** (decision 0317 as amended 2026-12-02 and 2026-12-28): every (prefix, form) a key names, and
/// every foreign id, numbered once, in arrival order; rows are only added. One table per process, shared (an `Arc`)
/// by everyone who parses or renders: the core and the journal's writer through its render face, the gateway reader,
/// the journal's walk and the door through its read face. A key read under one table is rendered by it; a key of
/// another table means nothing. [`OrderSessionsRender::with_parts`] lends parts under the table's lock: its closure
/// must not ask the table again.
#[derive(Debug)]
pub struct OrderSessions {
    tables: RwLock<Tables>,
}

impl Default for OrderSessions {
    fn default() -> Self {
        OrderSessions::new()
    }
}

#[cfg(debug_assertions)]
thread_local! {
    /// How many texts [`OrderSessions::parse`] parsed on this thread ([`parses_on_this_thread`]).
    static PARSES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// **How many texts this thread parsed into keys** (debug builds only; a debug check's own parses are not counted): a
/// test's proof that a path parses nothing on the thread it runs on (decision 0317: the core thread is handed keys).
#[cfg(debug_assertions)]
pub fn parses_on_this_thread() -> u64 {
    PARSES.with(std::cell::Cell::get)
}

impl OrderSessions {
    /// An empty table: the foreign row, and the empty id as foreign number 0 ([`OrderIdKey::EMPTY`]).
    pub fn new() -> OrderSessions {
        let empty = OrderClientId::default();
        let tables = Tables {
            rows: vec![SessionRow {
                prefix: Box::from(""),
                form: 0,
                labels: None,
                owner: RowOwner::Other,
            }],
            foreign: vec![empty.clone()],
            by_foreign: HashMap::from([(empty, OrderIdKey::EMPTY.number())]),
            ..Tables::default()
        };
        OrderSessions { tables: RwLock::new(tables) }
    }

    /// The row of `prefix` in `form`, added once with the labels and owner `read` gives.
    fn row_read(
        &self,
        prefix: &str,
        form: u8,
        read: impl FnOnce() -> (Option<OrderIdRowLabels>, RowOwner),
    ) -> u32 {
        fn find(t: &Tables, prefix: &str, form: u8) -> Option<u32> {
            t.by_prefix.get(prefix)?.iter().find(|(f, _)| *f == form).map(|&(_, row)| row)
        }
        if let Some(row) =
            find(&self.tables.read().unwrap_or_else(PoisonError::into_inner), prefix, form)
        {
            return row;
        }
        let mut t = self.tables.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(row) = find(&t, prefix, form) {
            return row;
        }
        let row = u32::try_from(t.rows.len()).unwrap_or(u32::MAX);
        let (labels, owner) = read();
        t.rows.push(SessionRow { prefix: Box::from(prefix), form, labels, owner });
        t.by_prefix.entry(Box::from(prefix)).or_default().push((form, row));
        row
    }

    /// The row of `<session><mark>` in canonical decimal: an arm's and a refusal's one body.
    fn marked_row(&self, space: OrderIdSpace, mark: char) -> u32 {
        let mut prefix = String::with_capacity(MAX_ORIGIN_LEN + 2 + 12);
        space.write_session(&mut prefix);
        prefix.push(mark);
        self.row_read(&prefix, 0, || (None, RowOwner::Other))
    }

    /// The number of the foreign id `text`, added once.
    fn foreign(&self, text: &str) -> u64 {
        let id = OrderClientId::new(text);
        let found =
            self.tables.read().unwrap_or_else(PoisonError::into_inner).by_foreign.get(&id).copied();
        if let Some(number) = found {
            return number;
        }
        let mut t = self.tables.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(&number) = t.by_foreign.get(&id) {
            return number;
        }
        let number = t.foreign.len() as u64;
        t.foreign.push(id.clone());
        t.by_foreign.insert(id, number);
        number
    }

    fn foreign_key(&self, text: &str) -> OrderIdKey {
        OrderIdKey::of(FOREIGN_SESSION, self.foreign(text), OrderIdSuffix::NONE)
    }

    /// [`OrderSessionsRead::parse`], not counted: a debug check's own, and a test's key (`test_support::key`, under `test-support`).
    pub fn parse_uncounted(&self, text: &str) -> OrderIdKey {
        match OrderIdKeyParts::split(text) {
            Some(parts) => self.key_of_parts(parts).unwrap_or_else(|| self.foreign_key(text)),
            None => self.foreign_key(text),
        }
    }

    /// The owner of `key`'s session row and its form; [`RowOwner::Other`] for a foreign key or a row past the table.
    fn owner_of(&self, key: OrderIdKey) -> (RowOwner, u8) {
        if !key.is_ours() {
            return (RowOwner::Other, 0);
        }
        let t = self.tables.read().unwrap_or_else(PoisonError::into_inner);
        t.rows.get(key.session() as usize).map_or((RowOwner::Other, 0), |row| (row.owner, row.form))
    }

    /// [`OrderSessionsRender::arm_row`], callable without the trait in scope.
    pub fn arm_row(&self, space: OrderIdSpace) -> u32 {
        self.marked_row(space, 'a')
    }

    /// [`OrderSessionsRender::refusal_row`], callable without the trait in scope.
    pub fn refusal_row(&self, space: OrderIdSpace) -> u32 {
        self.marked_row(space, 'r')
    }

    /// [`OrderSessionsRender::session_row`], callable without the trait in scope.
    pub fn session_row(&self, space: OrderIdSpace) -> u32 {
        let mut prefix = String::with_capacity(MAX_ORIGIN_LEN + 2 + 12);
        space.write_session(&mut prefix);
        self.row(&prefix, 0)
    }

    /// [`OrderSessionsRender::mint_row`], callable without the trait in scope.
    pub fn mint_row(
        &self,
        space: OrderIdSpace,
        tagged: bool,
        labels: OrderIdRowLabels,
        width: u8,
    ) -> u32 {
        // the words before `U`, as the mint writes them (`OrderClientIdPlan::mint`): `<tag>W` when the shape keeps it,
        // the source's letter, the strategy's code, the account's when the shape carries one
        let mut prefix = String::with_capacity(MAX_ORIGIN_LEN + 1 + 1 + 4 + 2);
        if let Some((_, tag_len)) = space.v2().filter(|_| tagged) {
            space.write_session(&mut prefix);
            prefix.truncate(tag_len);
        }
        prefix.push(char::from(labels.src.letter()));
        prefix.push_str(labels.strat.as_str());
        if let Some(account) = labels.account {
            prefix.push_str(account.as_str());
        }
        let tag = if tagged { space.tag() } else { 0 };
        let row =
            self.row_read(&prefix, width, || (Some(labels), RowOwner::V2 { tag, src: labels.src }));
        debug_assert_eq!(
            row_labels_of_prefix(&prefix, width),
            Some((labels, tag)),
            "a mint's row reads back to its labels"
        );
        row
    }

    /// [`OrderSessionsRender::key_of_external`], callable without the trait in scope: the text rendered from the parts,
    /// interned foreign. The key a parse of the text gives: no id of ours has the `EXT-` shape, so it never splits.
    pub fn key_of_external(&self, id: OrderIdExternal<'_>) -> OrderIdKey {
        let text = id.to_string();
        debug_assert!(
            OrderIdKeyParts::split(&text).is_none(),
            "an `EXT-` id is no id of ours: {text}"
        );
        self.foreign_key(&text)
    }

    /// [`OrderSessionsRender::lookup_external`], callable without the trait in scope.
    pub fn lookup_external(&self, id: OrderIdExternal<'_>) -> Option<OrderIdKey> {
        let id = OrderClientId::new(&id.to_string());
        let number =
            *self.tables.read().unwrap_or_else(PoisonError::into_inner).by_foreign.get(&id)?;
        Some(OrderIdKey::of(FOREIGN_SESSION, number, OrderIdSuffix::NONE))
    }

    /// [`OrderSessionsRender::key_reads_back`], callable without the trait in scope: its own text's parse, uncounted.
    pub fn key_reads_back(&self, key: OrderIdKey) -> bool {
        self.parse_uncounted(self.render(key).as_str()) == key
    }

    /// **The table behind a face a core handed a host** (decision 0317's amendment of 2026-12-29, the fence's P9): a
    /// core's handle, command sink, snapshot, event sender and boot hooks carry its table by the render face alone, and
    /// a host that reads text into that table (a door's parse, a file's ids, a scope of `with_order_table`) opens it
    /// here, by this type, which no crate of vike-core's closure can name.
    ///
    /// How often: once per host wiring of a core's table (a boot, a hook's call, a published frame), never on the
    /// fold.
    ///
    /// # Panics
    /// When `face` is another implementation's (a test's double): every core keys its orders under this table, the one
    /// `OrderSessionsNew` (`vike_execution::ExecutionClient::Sessions`), so this is an invariant between our own
    /// functions (decision 0302's verdict 1), never data.
    pub fn of_face(face: &Arc<dyn OrderSessionsRender>) -> Arc<OrderSessions> {
        Arc::clone(face)
            .into_any()
            .downcast::<OrderSessions>()
            .expect("every core keys its orders under OrderSessions, the one OrderSessionsNew")
    }

    /// [`OrderSessionsRender::render`], callable without the trait in scope.
    pub fn render(&self, key: OrderIdKey) -> OrderClientId {
        let t = self.tables.read().unwrap_or_else(PoisonError::into_inner);
        if !key.is_ours() {
            return usize::try_from(key.number())
                .ok()
                .and_then(|at| t.foreign.get(at))
                .cloned()
                .unwrap_or_default();
        }
        let Some(row) = t.rows.get(key.session() as usize) else {
            return OrderClientId::default();
        };
        let suffix = key.suffix().write();
        let parts = OrderIdKeyParts {
            prefix: &row.prefix,
            form: row.form,
            value: key.number(),
            suffix: suffix.as_str(),
        };
        parts.render().unwrap_or_default()
    }

    /// [`OrderSessionsRender::with_parts`], callable without the trait in scope.
    pub fn with_parts<R>(
        &self,
        key: OrderIdKey,
        f: impl FnOnce(Option<OrderIdKeyParts<'_>>) -> R,
    ) -> R {
        let t = self.tables.read().unwrap_or_else(PoisonError::into_inner);
        let row = t.rows.get(key.session() as usize).filter(|_| key.is_ours());
        let suffix = key.suffix().write();
        f(row.map(|row| OrderIdKeyParts {
            prefix: &row.prefix,
            form: row.form,
            value: key.number(),
            suffix: suffix.as_str(),
        }))
    }

    /// [`OrderSessionsRender::display`], callable without the trait in scope.
    pub fn display(&self, key: OrderIdKey) -> vike_model::orders::client_id::OrderIdKeyDisplay<'_> {
        OrderSessionsRender::display(self, key)
    }

    /// [`OrderSessionsRender::row_of`], callable without the trait in scope.
    pub fn row_of(&self, row: u32) -> Option<(Box<str>, u8)> {
        let t = self.tables.read().unwrap_or_else(PoisonError::into_inner);
        let at = usize::try_from(row).ok().filter(|&at| at != FOREIGN_SESSION as usize)?;
        t.rows.get(at).map(|r| (r.prefix.clone(), r.form))
    }

    /// [`OrderSessionsRender::row_labels`], callable without the trait in scope.
    pub fn row_labels(&self, key: OrderIdKey) -> Option<OrderIdRowLabels> {
        if !key.is_ours() || key.suffix().intent == 0 {
            return None;
        }
        let t = self.tables.read().unwrap_or_else(PoisonError::into_inner);
        t.rows.get(key.session() as usize)?.labels
    }

    /// [`OrderSessionsRender::origin_of`], callable without the trait in scope.
    pub fn origin_of(&self, key: OrderIdKey) -> Option<String> {
        origin_of_order_client_id(self.render(key).as_str()).map(str::to_owned)
    }

    /// [`OrderSessionsRender::shape_of`], callable without the trait in scope.
    pub fn shape_of(&self, key: OrderIdKey) -> Option<OrderIdShape> {
        if !key.is_ours() {
            return OrderIdShape::of_text(self.render(key).as_str());
        }
        let shape = {
            let t = self.tables.read().unwrap_or_else(PoisonError::into_inner);
            let row = t.rows.get(key.session() as usize)?;
            match row.labels {
                Some(labels) if key.suffix().intent != 0 => Some(OrderIdShape::V2(labels)),
                _ => {
                    let suffix = key.suffix().write();
                    let parts = OrderIdKeyParts {
                        prefix: &row.prefix,
                        form: row.form,
                        value: key.number(),
                        suffix: suffix.as_str(),
                    };
                    parts
                        .with_pieces(|pieces| reads_v1(&pieces))
                        .unwrap_or(false)
                        .then_some(OrderIdShape::V1)
                }
            }
        };
        debug_assert_eq!(
            shape,
            OrderIdShape::of_text(self.render(key).as_str()),
            "a key's shape is its text's"
        );
        shape
    }

    /// [`OrderSessionsRender::minted_by`], callable without the trait in scope.
    pub fn minted_by(&self, key: OrderIdKey, space: OrderIdSpace, sequence: u64) -> bool {
        match self.owner_of(key) {
            (RowOwner::V1(session), _) => {
                session == space && key.suffix() == OrderIdSuffix::NONE && key.number() < sequence
            }
            (RowOwner::V2 { tag, .. }, width) => {
                let span = 36u64.pow(u32::from(width));
                let base = space.v2().map_or(0, |(base, _)| base);
                space.is_v2()
                    && key.suffix().intent != 0
                    && key.number() < span
                    && space.admits_tag(tag, width)
                    && (key.number() + span - base % span) % span < sequence
            }
            (RowOwner::Other, _) => false,
        }
    }

    /// [`OrderSessionsRender::in_space`], callable without the trait in scope.
    pub fn in_space(&self, key: OrderIdKey, space: OrderIdSpace) -> bool {
        match self.owner_of(key) {
            (RowOwner::V1(session), _) => session == space && key.suffix() == OrderIdSuffix::NONE,
            (RowOwner::V2 { tag, src }, width) => {
                space.is_v2()
                    && key.suffix().intent != 0
                    && key.number() < 36u64.pow(u32::from(width))
                    && matches!(src, OrderClientIdSource::Strategy | OrderClientIdSource::Engine)
                    && space.admits_tag(tag, width)
            }
            (RowOwner::Other, _) => false,
        }
    }

    /// [`OrderSessionsRender::session_off_shape`], callable without the trait in scope.
    pub fn session_off_shape(&self, session: &str) -> u32 {
        let mut t = self.tables.write().unwrap_or_else(PoisonError::into_inner);
        let at = t.off_shape.iter().position(|s| **s == *session).unwrap_or_else(|| {
            t.off_shape.push(Box::from(session));
            t.off_shape.len() - 1
        });
        u32::try_from(at).unwrap_or(u32::MAX)
    }

    /// [`OrderSessionsRender::minted_by_off_shape`], callable without the trait in scope.
    pub fn minted_by_off_shape(&self, key: OrderIdKey, session: u32, sequence: u64) -> bool {
        if key.is_ours() {
            return false;
        }
        let t = self.tables.read().unwrap_or_else(PoisonError::into_inner);
        let id = usize::try_from(key.number()).ok().and_then(|at| t.foreign.get(at));
        let session = usize::try_from(session).ok().and_then(|at| t.off_shape.get(at));
        id.zip(session)
            .is_some_and(|(id, session)| order_client_id_minted_by(id.as_str(), session, sequence))
    }

    /// [`OrderSessionsRender::foreign_of`], callable without the trait in scope.
    pub fn foreign_of(&self, number: u64) -> Option<OrderClientId> {
        let t = self.tables.read().unwrap_or_else(PoisonError::into_inner);
        usize::try_from(number).ok().and_then(|at| t.foreign.get(at)).cloned()
    }

    /// [`OrderSessionsRender::rows`], callable without the trait in scope.
    pub fn rows(&self) -> usize {
        self.tables.read().unwrap_or_else(PoisonError::into_inner).rows.len()
    }

    /// [`OrderSessionsRender::foreign_ids`], callable without the trait in scope.
    pub fn foreign_ids(&self) -> usize {
        self.tables.read().unwrap_or_else(PoisonError::into_inner).foreign.len()
    }

    /// [`OrderSessionsRead::row`], callable without the trait in scope.
    pub fn row(&self, prefix: &str, form: u8) -> u32 {
        self.row_read(prefix, form, || {
            let labels = row_labels_of_prefix(prefix, form);
            (labels.map(|(labels, _)| labels), RowOwner::of_row(prefix, form, labels))
        })
    }

    /// [`OrderSessionsRead::parse`], callable without the trait in scope.
    pub fn parse(&self, text: &str) -> OrderIdKey {
        #[cfg(debug_assertions)]
        PARSES.with(|n| n.set(n.get() + 1));
        self.parse_uncounted(text)
    }

    /// [`OrderSessionsRead::lookup`], callable without the trait in scope.
    pub fn lookup(&self, text: &str) -> Option<OrderIdKey> {
        let t = self.tables.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(parts) = OrderIdKeyParts::split(text)
            && let Some(suffix) = OrderIdSuffix::read(parts.suffix.as_bytes())
        {
            let rows = t.by_prefix.get(parts.prefix)?;
            let &(_, row) = rows.iter().find(|(form, _)| *form == parts.form)?;
            return Some(OrderIdKey::of(row, parts.value, suffix));
        }
        let number = *t.by_foreign.get(&OrderClientId::new(text))?;
        Some(OrderIdKey::of(FOREIGN_SESSION, number, OrderIdSuffix::NONE))
    }

    /// [`OrderSessionsRead::key_of_parts`], callable without the trait in scope.
    pub fn key_of_parts(&self, parts: OrderIdKeyParts<'_>) -> Option<OrderIdKey> {
        let suffix = OrderIdSuffix::read(parts.suffix.as_bytes())?;
        Some(OrderIdKey::of(self.row(parts.prefix, parts.form), parts.value, suffix))
    }
}

impl OrderSessionsRender for OrderSessions {
    fn as_face(&self) -> &dyn OrderSessionsRender {
        self
    }

    fn into_face(self: Arc<Self>) -> Arc<dyn OrderSessionsRender> {
        self
    }

    fn into_any(self: Arc<Self>) -> Arc<dyn std::any::Any + Send + Sync> {
        self
    }

    fn arm_row(&self, space: OrderIdSpace) -> u32 {
        OrderSessions::arm_row(self, space)
    }

    fn refusal_row(&self, space: OrderIdSpace) -> u32 {
        OrderSessions::refusal_row(self, space)
    }

    fn session_row(&self, space: OrderIdSpace) -> u32 {
        OrderSessions::session_row(self, space)
    }

    fn mint_row(
        &self,
        space: OrderIdSpace,
        tagged: bool,
        labels: OrderIdRowLabels,
        width: u8,
    ) -> u32 {
        OrderSessions::mint_row(self, space, tagged, labels, width)
    }

    fn key_of_external(&self, id: OrderIdExternal<'_>) -> OrderIdKey {
        OrderSessions::key_of_external(self, id)
    }

    fn lookup_external(&self, id: OrderIdExternal<'_>) -> Option<OrderIdKey> {
        OrderSessions::lookup_external(self, id)
    }

    fn key_reads_back(&self, key: OrderIdKey) -> bool {
        OrderSessions::key_reads_back(self, key)
    }

    fn render(&self, key: OrderIdKey) -> OrderClientId {
        OrderSessions::render(self, key)
    }

    fn with_parts_lent(&self, key: OrderIdKey, f: &mut dyn FnMut(Option<OrderIdKeyParts<'_>>)) {
        self.with_parts(key, f);
    }

    fn with_parts<R>(
        &self,
        key: OrderIdKey,
        f: impl FnOnce(Option<OrderIdKeyParts<'_>>) -> R,
    ) -> R {
        OrderSessions::with_parts(self, key, f)
    }

    fn row_of(&self, row: u32) -> Option<(Box<str>, u8)> {
        OrderSessions::row_of(self, row)
    }

    fn row_labels(&self, key: OrderIdKey) -> Option<OrderIdRowLabels> {
        OrderSessions::row_labels(self, key)
    }

    fn origin_of(&self, key: OrderIdKey) -> Option<String> {
        OrderSessions::origin_of(self, key)
    }

    fn shape_of(&self, key: OrderIdKey) -> Option<OrderIdShape> {
        OrderSessions::shape_of(self, key)
    }

    fn minted_by(&self, key: OrderIdKey, space: OrderIdSpace, sequence: u64) -> bool {
        OrderSessions::minted_by(self, key, space, sequence)
    }

    fn in_space(&self, key: OrderIdKey, space: OrderIdSpace) -> bool {
        OrderSessions::in_space(self, key, space)
    }

    fn session_off_shape(&self, session: &str) -> u32 {
        OrderSessions::session_off_shape(self, session)
    }

    fn minted_by_off_shape(&self, key: OrderIdKey, session: u32, sequence: u64) -> bool {
        OrderSessions::minted_by_off_shape(self, key, session, sequence)
    }

    fn foreign_of(&self, number: u64) -> Option<OrderClientId> {
        OrderSessions::foreign_of(self, number)
    }

    fn rows(&self) -> usize {
        OrderSessions::rows(self)
    }

    fn foreign_ids(&self) -> usize {
        OrderSessions::foreign_ids(self)
    }
}

impl OrderSessionsRead for OrderSessions {
    fn as_reader(&self) -> &dyn OrderSessionsRead {
        self
    }

    fn into_reader(self: Arc<Self>) -> Arc<dyn OrderSessionsRead> {
        self
    }

    fn row(&self, prefix: &str, form: u8) -> u32 {
        OrderSessions::row(self, prefix, form)
    }

    fn parse(&self, text: &str) -> OrderIdKey {
        OrderSessions::parse(self, text)
    }

    fn lookup(&self, text: &str) -> Option<OrderIdKey> {
        OrderSessions::lookup(self, text)
    }

    fn key_of_parts(&self, parts: OrderIdKeyParts<'_>) -> Option<OrderIdKey> {
        OrderSessions::key_of_parts(self, parts)
    }
}

impl OrderSessionsNew for OrderSessions {
    fn new_order_sessions() -> Arc<Self> {
        #[cfg(any(test, feature = "test-support"))]
        return test_support::table();
        #[cfg(not(any(test, feature = "test-support")))]
        Arc::new(OrderSessions::new())
    }
}

/// **The process's test order table and its keys**: what a test of any crate keys a text with (`key("c1")`), the one
/// table every thread of a test process shares, as a core's one table is (decision 0317). Gated: a default build
/// compiles none of it, and a consumer enables `vike-order-sessions/test-support` on a DEV edge only.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use std::sync::{Arc, LazyLock};

    use vike_model::orders::client_id::{OrderClientId, OrderIdKey, OrderSessionsRead};

    use super::OrderSessions;

    /// The process's test order table ([`table`]).
    static TABLE: LazyLock<Arc<OrderSessions>> = LazyLock::new(|| Arc::new(OrderSessions::new()));

    /// **The process's test order table**, the one [`key`] parses into. ONE for every thread, as a core's one table
    /// is (decision 0317): a double the core thread calls renders what the test thread keyed. A builder that shares its
    /// sessions (`vike_execution`'s `OrderRegistry::share_sessions`) adopts it, so a test's keys and the code's are one
    /// table's: a key means something only under the table that gave it. nextest runs each test in a process of its
    /// own.
    pub fn table() -> Arc<OrderSessions> {
        Arc::clone(&TABLE)
    }

    /// The [`table`] by its render face: what a core lends a host's hook (`vike_execution`'s `OrderOwnersHook::start`),
    /// which the hook opens ([`OrderSessions::of_face`]).
    pub fn face() -> Arc<dyn vike_model::orders::client_id::OrderSessionsRender> {
        table()
    }

    /// `text`'s key in the [`table`]: a test's `key("c1")`. Not counted as a parse, so `parses_on_this_thread` still
    /// counts the code's parses alone.
    pub fn key(text: &str) -> OrderIdKey {
        TABLE.parse_uncounted(text)
    }

    /// `text`'s key in the [`table`] as a bracket's stem ([`OrderSessionsRead::key_of_stem`]): a test's sender's stem,
    /// typed as the tradehub's door types it.
    pub fn stem_key(text: &str) -> OrderIdKey {
        TABLE.key_of_stem(text)
    }

    /// [`key`] of each text, in order.
    pub fn keys(texts: &[&str]) -> Vec<OrderIdKey> {
        texts.iter().map(|text| key(text)).collect()
    }

    /// The text `key` names in the [`table`]: [`key`]'s way back, what a test compares or prints.
    pub fn name(key: OrderIdKey) -> OrderClientId {
        TABLE.render(key)
    }

    /// `f` with the [`table`] in scope (`with_order_table`): where a test serializes or reads a key itself, as the
    /// journal's and the wire's own scopes do for the code.
    pub fn in_table<R>(f: impl FnOnce() -> R) -> R {
        vike_model::orders::client_id::with_order_table(&table(), f)
    }
}
