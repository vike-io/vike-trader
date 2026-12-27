//! `error_enum!`: how a refusal is declared, exported at this crate's root as `vike_errors::error_enum!` (an
//! exported `macro_rules!` has no module path). It moved here from `vike-utility` (decision 0319); the carrier types its
//! expansion names stayed there (`vike_utility::errors`: `Declared`, `CarriedRefusal`, `render_refusal`).
//!
//! **A decision about an error is made on a type, never on its text.** A refusal enum gives code a
//! variant and an id to decide on; its text is for a person and may be reworded freely.
//!
//! One declaration per refusal enum. Each variant carries ONE text literal, a `format!` string over the variant's
//! own fields, and ONE id, readable dotted or snake words set in the declaration (never derived from the variant's
//! position):
//! ```text
//! vike_errors::error_enum! {
//!     /// The doc.
//!     #[derive(Debug, Clone, PartialEq)]
//!     pub enum RefusalBacktestProfile with ids RefusalBacktestProfileId {
//!         /// The variant's doc.
//!         StepShorterThanTest { step: u32, test: u32 }
//!             => "profile.walkforward.step_shorter_than_test":
//!                "walkforward step {step} is shorter than its test window {test}",
//!         Empty => "profile.empty": "the profile is empty",
//!     }
//! }
//! ```
//! From that one table it generates:
//! - the refusal enum itself (its attributes and docs as written), with `Display` writing the literal
//!   through `write!`, so the compiler checks every `{hole}` against the variant's fields (`{word:?}`
//!   works) and a field the text never names is an unused-variable warning;
//! - the ID enum (here `RefusalBacktestProfileId`, `Debug, Clone, Copy, PartialEq, Eq, Hash`) through
//!   `vike_utility::word_enum!`'s DEFINING form, one unit member per variant: its `word()` is the id, `ALL` the closed
//!   list a published catalog walks, `WORDS` every id, `from_word` the exact reader of an id that came
//!   back (`None` for one this build does not know), `number()` the `vike_errors::ErrorId` a wire carries for it and
//!   `from_number` the reader of one that came back as its number (what a client decides on). An id listed twice is
//!   an unreachable arm;
//! - `id()` on the refusal and `template()` on both: the literal itself, its holes unfilled, which is
//!   what a catalog publishes;
//! - `rendered()` on the refusal: `vike_utility::errors::render_refusal` of its shown id (`shown_id()`, below) and
//!   its text, what a surface SHOWS. Its `Display` stays the bare text, for a frame's text, an event's reason
//!   and a carrier's hole. Every id is published in the workspace's `refusals.json` and in the screens' generated
//!   directory, `vike-errors-table`, both written by `xtask/src/errors_table.rs` from every declaration's id, text,
//!   fields and outcome read from source (the catalog checked against the compiled enums by
//!   `crates/vike-backend/tests/refusal_catalog.rs`);
//! - `carried()` on the refusal: the `vike_utility::errors::CarriedRefusal` a producer hands across a seam that holds
//!   no refusal enum, in place of `.to_string()`, which would drop the id;
//! - `error_code()` on the refusal: the `vike_errors::ErrorCode` it travels as (decision 0319), its own id's number
//!   and its fields as params in declared order, and `vike_errors::AsParam` on it, so a refusal carried in another's
//!   field is that field's `Error` param, and `vike_errors::ListItem`, so it is a sub-note item of a
//!   `vike_errors::List`;
//! - `checked_error()` on the refusal and `vike_errors::ErrorEnum` on it: the gate (below, "The gate: an error renders
//!   back to its text"), `error_code()` only when that code alone renders back to the refusal's text;
//! - `vike_utility::errors::Declared` on the refusal, its shown id;
//! - `failure_outcome()` on the ID enum: what a call refused with that id DID, in the four words every caller decides
//!   on (`vike_utility::errors::FailureOutcome`), declared in the table (below, "What a refusal means for asking
//!   again"). The published catalog states it for every id (`crates/vike-backend/tests/refusal_catalog.rs`);
//! - `params()` on the ID enum: the variant's field names in declared order, the order of `error_code()`'s
//!   positional params, which the published catalog states for every id so a screen that links no table words them
//!   (its check against the compiled code reads them here).
//!
//! **The caller links `vike-utility` too**: the expansion names `::vike_utility::word_enum!`,
//! `::vike_utility::errors` and `::vike_utility::fnv`, and this crate links no `vike-*` crate (its crate doc says why).
//!
//! **No generated member warns unused.** A refusal enum may sit in a crate-PRIVATE position (a binary's
//! module, a test) and be only displayed. In another crate rustc drops the `dead_code` lint for an item a
//! foreign macro made (`crates/vike-errors/tests/error_enum_private.rs`); in this crate it would fire
//! (`crates/vike-errors/src/error_enum_tests.rs`'s `DisplayedOnly`), so the refusal's `Display` names every
//! generated member and each is live wherever the refusal is, whatever crate declares it.
//!
//! The variant's id is part of the published contract once a surface shows it: keep it when the text
//! is reworded, and add a new variant rather than repurpose an id.
//!
//! # A carrier shows ONE id
//!
//! A variant that only forwards another refusal is marked `carries <field>`, its field any
//! `vike_utility::errors::Declared` value (a refusal enum, a `CarriedRefusal`):
//! ```text
//!     StrategyCostRefused { refusal: RefusalFillsCost } => carries refusal,
//!         "profile.strategy.cost_refused": "{refusal}",
//! ```
//! Its `shown_id()` is the carried refusal's id when that has one, else the variant's own (`id()` stays the
//! variant's own: a type to decide on). `rendered()` and `carried()` read it, so a refusal wrapped in carriers
//! at any depth shows its innermost id, once; the screens' directory reads the same marker
//! (`vike_errors_table::Entry::carries`), so the `error` it travels as (its OWN id, as `error_code()`) is bracketed
//! there under that innermost id too. The marker is opt-in: a variant whose own id is the news (a row that holds
//! another sentence as its detail) stays unmarked and shows its own.
//!
//! # The gate: an error renders back to its text
//!
//! An `error` may travel beside a text, and the text stop, only when a screen puts that `error` back into EXACTLY the
//! text (decision 0319's step 3, "render(error) == reason"). `checked_error()` decides it for each VALUE, at the
//! producer: the variant's literal filled from `error_code()`'s params by `vike_errors::render_template_with` (the
//! renderer `vike-errors-table` runs, under the variant's field names, the table's param names), a carried refusal's
//! hole by that refusal's own words under the same rule, compared with `Display`. `None` when they differ: a hole
//! names no field (an in-scope const), a spec the renderer does not write (`{x:>8}`), a spec it writes another way
//! (`{x:?}` on a field whose type is not text: the param is its `Display`; an `f32`, which travels as an `f64`), or a
//! carried refusal that does not render. So a producer sets `error` through `checked_error()`, never through
//! `error_code()`: an `error` it sets always renders to its text, whatever the variant and its values, and a variant
//! that fails keeps its text until it is given the fields its text needs.
//!
//! A list is a `vike_errors::List` field: `List::texts` of ids written `{x}`, `List::of` of typed items written
//! under the item's spec (`{sizes:#.8}`), and `List::of` of sub-notes (a refusal enum of its own, one per item) for a
//! composite item (`{symbol} {size:#.8}`) or an affix (`#{row}`); the gate hands the renderer each sub-note's words.
//! A size written to at most N places without its trailing zeros is a `vike_errors::TrimmedFloat` field written
//! `{x:#.N}` (`crates/vike-errors/src/field_types.rs`). A plain `f64` under `#.N` does not render back: Rust's own
//! `#` writes its zeros.
//!
//! # A sentence of more than MAX_PARAMS holes nests a sub-note
//!
//! An `ErrorCode` holds at most `vike_errors::MAX_PARAMS` params, and `error_code()` fails the BUILD of a variant
//! with more fields (that constant's doc says why the bound stays). A wider sentence takes a run of its holes that
//! reads as one phrase into a refusal enum of its own, and holds that as ONE field. The field travels as one `Error`
//! param, and the screen and the gate write its words in its hole, byte for byte:
//! ```text
//!     // `{room} of {venue} {symbol}`, one field, so a sentence of ten holes holds eight:
//!     Open { room: f64, venue: Venue, symbol: Symbol } => "core.held_stop.open": "{room} of {venue} {symbol}",
//!     // and, in the wider sentence's enum, `open: NoteOpen` written `{open}`:
//!     Rearmed { arm: OrderClientId, new_arm: OrderClientId, close: NoteClose, open: NoteOpen, qty: f64,
//!               trigger: f64, n: u8, max: u8 }
//!         => "core.held_stop.rearmed": "... the close it sent {close}, and {open} is still open. ...",
//! ```
//! The sub-note's id is published like any other (`refusals.json`, the screens' table). It stays unmarked (no
//! `carries`), since the sentence's own id is the news. Each level of nesting counts toward
//! `vike_errors::MAX_ERROR_DEPTH`.
//!
//! # What a refusal means for asking again
//!
//! A variant whose refusal means anything but a final no says so ONCE, beside its id, with `outcome <word>`
//! (after a `carries` marker, before the id), the word a `vike_utility::errors::FailureOutcome` variant:
//! ```text
//!     Busy => outcome NotNow, "tradehub.busy": "busy: the core is saturated",
//! ```
//! An unmarked variant is `Refused`: asking again gets the same answer. `failure_outcome()` on the id enum reads
//! the column, so a client decides "ask again later" or "no" on an id it read back (`from_word`), with no table of
//! its own.
//!
//! # A retired id
//!
//! A variant no new code builds, kept so a code an older build stored still renders, says so FIRST after its `=>`
//! (before `carries` and `outcome`; the variant's attribute run cannot take it, since `macro_rules!` would see a
//! `meta` fragment and the word alive at one token):
//! ```text
//!     Gone { why: String } => #[retired] "tradehub.gone": "gone: {why}",
//! ```
//! `retired()` on the id enum reads it, and the screens' table lists it (`vike_errors_table`'s `RETIRED_IDS`).
//! `float_positions()` is the variant's float params as bits, for the run-time check's float rule.

/// Declare a refusal enum, its id enum and their members from one table; see
/// `crates/vike-errors/src/error_enum.rs`'s module doc for the form and what it generates.
#[macro_export]
macro_rules! error_enum {
    // `shown_id`'s value for one variant: its own id, or the `carries` field's when that has one.
    (@shown $own:expr) => { $own };
    (@shown $own:expr, $carried:ident) => {
        ::vike_utility::errors::Declared::declared_id($carried).unwrap_or($own)
    };
    // `failure_outcome`'s value for one variant: its `outcome` word, else `Refused`.
    (@outcome) => { ::vike_utility::errors::FailureOutcome::Refused };
    (@outcome $outcome:ident) => { ::vike_utility::errors::FailureOutcome::$outcome };
    // `retired`'s value for one variant: whether its table row carries `#[retired]` after its `=>`.
    (@retired) => { false };
    (@retired retired) => { true };
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident with ids $id:ident {
            $(
                $(#[$variant_meta:meta])*
                $variant:ident $({ $($field:ident : $field_type:ty),+ $(,)? })?
                    => $(#[$retired:ident])? $(carries $carried:ident,)? $(outcome $outcome:ident,)?
                       $id_word:literal : $text:literal,
            )+
        }
    ) => {
        $(#[$meta])*
        $vis enum $name {
            $($(#[$variant_meta])* $variant $({ $($field : $field_type),+ })?,)+
        }

        ::vike_utility::word_enum! {
            /// The stable id of each variant of the refusal enum declared beside it by
            /// `vike_errors::error_enum!`: its `word()` is the id a person reads.
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
            $vis enum $id {
                $($variant => $id_word,)+
            }
        }

        impl $id {
            /// The text template of this id: the variant's one literal, its `{holes}` unfilled.
            #[must_use]
            pub const fn template(self) -> &'static str {
                match self {
                    $($id::$variant => $text,)+
                }
            }

            /// This id's number (`vike_errors::ErrorId`, the FNV-1a 64 of its word): what a wire carries for it.
            #[must_use]
            pub fn number(self) -> $crate::ErrorId {
                $crate::ErrorId(::vike_utility::fnv::fnv1a64(self.word().as_bytes()))
            }

            /// The id whose number is `number` (one that came back on a wire), `None` for one this enum does not
            /// declare: what a client decides on, never the word a reader holds it as.
            #[must_use]
            pub fn from_number(number: $crate::ErrorId) -> ::core::option::Option<Self> {
                Self::ALL.iter().copied().find(|id| id.number() == number)
            }

            /// What a call refused with this id DID: its `outcome` word in the table, else `Refused`
            /// (`vike_errors::error_enum!`'s doc, "What a refusal means for asking again").
            #[must_use]
            pub const fn failure_outcome(self) -> ::vike_utility::errors::FailureOutcome {
                match self {
                    $($id::$variant => $crate::error_enum!(@outcome $($outcome)?),)+
                }
            }

            /// The variant's field names in declared order: the order of `error_code()`'s positional params.
            #[must_use]
            pub const fn params(self) -> &'static [&'static str] {
                match self {
                    $($id::$variant => &[$($(::core::stringify!($field)),+)?],)+
                }
            }

            /// Whether this id is RETIRED (`#[retired]` after its `=>`): still declared, so a code an older build
            /// stored still renders, and built by no new code.
            #[must_use]
            #[inline]
            pub const fn retired(self) -> bool {
                match self {
                    $($id::$variant => $crate::error_enum!(@retired $($retired)?),)+
                }
            }

            /// The variant's FLOAT positions, bit `n` for its `n`th param (`f64`, `f32`, `vike_errors::TrimmedFloat`):
            /// where the run-time check (PR 1c) accepts a `Text` only as `NaN`, `inf` or `-inf`.
            #[must_use]
            #[inline]
            pub fn float_positions(self) -> u8 {
                use $crate::param_of::{IsFloat, NotFloat};
                // Names the two, so a table of unit variants (no field reads them) leaves no import unused.
                let _ = ::core::marker::PhantomData::<(&dyn IsFloat, &dyn NotFloat)>;
                let floats: &[bool] = match self {
                    $($id::$variant => &[$($(
                        (&$crate::param_of::FloatProbe::<$field_type>::new()).is_float()
                    ),+)?],)+
                };
                floats.iter().rev().fold(0, |bits, &float| (bits << 1) | u8::from(float))
            }
        }

        impl $name {
            /// This refusal's id.
            #[must_use]
            pub const fn id(&self) -> $id {
                match self {
                    $($name::$variant { .. } => $id::$variant,)+
                }
            }

            /// This refusal's text template: its variant's one literal, its `{holes}` unfilled.
            #[must_use]
            pub const fn template(&self) -> &'static str {
                self.id().template()
            }

            /// The one id a person reads for this refusal: a `carries` variant's carried id when that has one,
            /// else this variant's own (`vike_errors::error_enum!`'s doc, "A carrier shows ONE id").
            #[must_use]
            pub fn shown_id(&self) -> &str {
                match self {
                    $($name::$variant { $($carried,)? .. } =>
                        $crate::error_enum!(@shown $id::$variant.word() $(, $carried)?),)+
                }
            }

            /// The one text a person reads for this refusal, `error [<shown id>]: <text>`
            /// (`vike_utility::errors::render_refusal`). `Display` stays the bare text: a frame's text, an event's
            /// reason and a carrier's hole are that.
            #[must_use]
            pub fn rendered(&self) -> ::std::string::String {
                ::vike_utility::errors::render_refusal(self.shown_id(), self)
            }

            /// This refusal handed across a seam that holds no refusal enum, its shown id kept: what a producer
            /// hands in place of `.to_string()`.
            #[must_use]
            pub fn carried(&self) -> ::vike_utility::errors::CarriedRefusal {
                ::vike_utility::errors::CarriedRefusal::new(
                    ::core::option::Option::Some(self.shown_id().to_owned()),
                    ::std::string::ToString::to_string(self),
                )
            }

            /// This refusal as it travels (decision 0319): its OWN id's number (a carrier's too, as `id()`) and its
            /// fields in declared order, each through `vike_errors::AsParam` (a carried refusal enum is an `Error`
            /// param), else its `Display`, else its `Debug`.
            #[must_use]
            pub fn error_code(&self) -> $crate::ErrorCode {
                use $crate::param_of::{ByDebug, ByDisplay, ByKind};
                // Names the three, so a table of unit variants (no field reads them) leaves no import unused.
                let _ = ::core::marker::PhantomData::<(&dyn ByKind, &dyn ByDisplay, &dyn ByDebug)>;
                let id = self.id().number();
                match self {
                    $($name::$variant $({ $($field),+ })? => $crate::ErrorCode::of(id, [
                        $($((&&&$crate::param_of::ParamOf($field)).param()),+)?
                    ]),)+
                }
            }
        }

        impl $name {
            /// **The gate** (`vike_errors::error_enum!`'s doc, "The gate: an error renders back to its text"):
            /// [`Self::error_code`] when a screen renders that code alone back to EXACTLY this refusal's text, else
            /// `None`, and its text must travel. What a producer sets an `error` beside a text through.
            #[must_use]
            pub fn checked_error(&self) -> ::core::option::Option<$crate::ErrorCode> {
                use $crate::param_of::{ByRefusal, NotRefusal};
                // Names the two, so a table of unit variants (no field reads them) leaves no import unused.
                let _ = ::core::marker::PhantomData::<(&dyn ByRefusal, &dyn NotRefusal)>;
                let code = self.error_code();
                let words = match self {
                    $($name::$variant $({ $($field),+ })? => {
                        let names: &[&str] = &[$($(::core::stringify!($field)),+)?];
                        // per field, the words of what it carries: a refusal's, a list's sub-notes' (under the list's
                        // key, `vike_errors::List`'s `notes_words`), none
                        let carried: &[::core::option::Option<($crate::ErrorCode, ::std::string::String)>] =
                            &[$($((&&$crate::param_of::ParamOf($field)).carried_words()),+)?];
                        $crate::render_template_with($text, names, code.params(), &|inner| {
                            carried
                                .iter()
                                .flatten()
                                .find(|(known, _)| *known == inner)
                                .map(|(_, words)| words.clone())
                        })
                    })+
                };
                (words? == ::std::string::ToString::to_string(self)).then_some(code)
            }
        }

        impl $crate::ErrorEnum for $name {
            fn checked_error(&self) -> ::core::option::Option<$crate::ErrorCode> {
                $name::checked_error(self)
            }
        }

        /// A refusal carried in another's field travels as that field's `Error` param.
        impl $crate::AsParam for $name {
            fn as_param(&self) -> $crate::ParamValue {
                $crate::ParamValue::error(self.error_code())
            }
        }

        /// A refusal is a sub-note item of a `vike_errors::List`, written in its own words. `#[inline]`, so a
        /// catalog that lists none of its own refusals emits no code for it (`vike_errors::param_of`'s ⚠).
        impl $crate::ListItem for $name {
            #[inline]
            fn renders_back(&self) -> bool {
                $name::checked_error(self).is_some()
            }
        }

        impl ::vike_utility::errors::Declared for $name {
            fn declared_id(&self) -> ::core::option::Option<&str> {
                ::core::option::Option::Some(self.shown_id())
            }
        }

        impl ::core::fmt::Display for $name {
            fn fmt(&self, formatter: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                // Names every generated member (`template` reaches `id` and the id's `template`, `rendered`
                // reaches `shown_id`, `parse` reaches `ALL` and `word`), so none is `dead_code` while the refusal
                // is used: see the module doc.
                let _ = (
                    $name::template,
                    $name::rendered,
                    $name::carried,
                    $name::error_code,
                    $name::checked_error,
                    &$id::WORDS,
                    $id::from_word,
                    $id::failure_outcome,
                    $id::params,
                    $id::from_number,
                    $id::parse,
                    $id::retired,
                    $id::float_positions,
                );
                match self {
                    $($name::$variant $({ $($field),+ })? => ::core::write!(formatter, $text),)+
                }
            }
        }
    };
}

#[path = "error_enum_tests.rs"]
#[cfg(test)]
mod error_enum_tests;
