//! The prose halves of `secrets --help` and `account --help`: the two planes' `long_about`.

/// The prose half of `secrets --help`: what each sub-verb does, with its refusals and examples.
/// The account table's verbs are `account --help`'s ([`ACCOUNT_LONG_ABOUT`]).
/// The usage line and the option table are `clap`'s, derived from the grammar in `grammar.rs`.
pub(super) const LONG_ABOUT: &str = "\
subcommands:
  ls        print the KEY NAMES held in the store (never the values), the
            ACCOUNT rows (id, venue, tier, label, active) with the names each
            owns, and the names no account owns (the deployment's own)
  path      print the store's path, whether it exists, and whether its mode
            exposes it beyond its owner (both subcommands warn about that)
  set --id ID FIELD
  set --venue VENUE [--label LABEL] FIELD
  set NAME  upsert ONE credential into an EXISTING store, leaving every other row
            as it is. The VALUE never appears on the command line — stdin, or a
            named environment variable, and nothing else:
              printf %s \"$SECRET\" | vike-trader secrets set --id 7 API_KEY
              vike-trader secrets set --id 7 API_SECRET --from-env SECRET_VAR
            A credential belongs to its ACCOUNT, and the account's tier is its
            row's: create the account with its tier FIRST (`vike-trader account add
            --venue V --tier paper|demo|live`), then write its FIELDS. A write
            never creates an account and never chooses a tier.
            --id ID writes FIELD of account row ID (`vike-trader account ls` lists
            the ids); an id no row carries is refused, naming `account add`.
            --venue VENUE [--label LABEL] writes FIELD of the ONE ACTIVE account
            of that venue and label (no --label = the unlabelled account) —
            refused, naming the ids, when there is none or more than one.
            FIELD is a word of the venue's credential schema (API_KEY,
            API_SECRET, API_PASSPHRASE; LOGIN, PASSWORD; …): one the venue does
            not carry is refused, listing the venue's fields. A VENUE-wide
            field (cTrader's CLIENT_ID / CLIENT_SECRET) is one value for every
            account of the venue and takes --venue VENUE alone.
            A write that lands on an account is told to the running gatewayhub
            (through the datahub, the account's id and no value), which
            reconnects that account alone on the new credentials, cancelling
            no order; with no gatewayhub running it takes effect at the next
            start. One line says which.
            Plain `set NAME` writes the DEPLOYMENT's own names only: the NAMED
            credentials the workspace reads out of the store by name (the
            pager's Telegram token/chat id and webhook URL, the Telegram control
            bot, the collector and data-API keys, the JForex tool paths and the
            builder fees — a CLOSED list), an attribution code
            ({VENUE}_BROKER_CODE / {VENUE}_BUILDER_CODE), the IBKR gateway
            logins, or a deployment name this box's store ALREADY holds.
            Anything else is refused BY NAME, pointing at --id. The NODE
            keys are refused on purpose: `vike-trader backend mint-missing` MINTS
            the ones a box lacks (`gatewayhub setup` replaces the gatewayhub's)
            — the refusal names the route instead of sending you to an editor.
            An absent store is refused too — create the EMPTY one with `init`
  rm KEY    take ONE key OUT of the store, so it reads as ABSENT (absent
            credentials are the live gate: the account it belonged to does not
            run; the running gatewayhub is told, as for `set`, and reconnects
            that account without it). It takes NO value, in any form. The typed
            confirm must equal the key exactly, and nothing pre-fills it:
              vike-trader secrets rm ACME_LIVE_API_KEY --dry-run --confirm ACME_LIVE_API_KEY
              vike-trader secrets rm ACME_LIVE_API_KEY --confirm ACME_LIVE_API_KEY
            The row is RETIRED, never erased: it stays in the database as the
            evidence of the delete (and the one way back), and `secrets set`
            adds the key again. Refused BY NAME: a key this store does not hold,
            a hub key (those are minted — `backend mint-missing`, and
            `gatewayhub setup --rotate` replaces the gatewayhub's), and one spelling of a credential another spelling
            still answers for (remove the other one first). Prints the key, the
            account it belongs to and the store, never a value; journalled
  init      create the EMPTY store — the settings database, born split:
            <project>/settings/rows/settings.db and <project>/settings/db/keys.db,
            no credential, no account — on a box that starts fresh. The database then answers for every credential
            here; add accounts with `vike-trader account add` and their keys with
            `secrets set`. Safe to re-run: an existing store
            is left untouched, and a store at any other schema is refused, never
            converted.
            Rehearse it first:
              vike-trader secrets init --dry-run
              vike-trader secrets init
  split     SPLIT the store: <project>/settings/db/vike.db is COPIED into
            <project>/settings/rows/settings.db (every row, each venue key's value
            replaced by a marker) and <project>/settings/db/keys.db (those values),
            checked table by table, and vike.db is left as it was: nothing writes
            or compares it after the split. On a split store it copies the hub
            keys, device keys and invitations into keys.db (refusing, FAILED and
            naming the table, when the copy differs) and writes a marker over
            settings.db's copies of them. The server start runs it before any
            daemon; safe to re-run.
  copy-hub-keys
            COPY the daemons' hub keys (the vike-gatewayhub HMAC keys and the
            vike-datahub strategy-lane key; --only datahub|gatewayhub narrows
            it) from ANOTHER project's settings
            database into this one — so a box serves or dials with the SAME
            keys every existing client daemon already holds, where
            `gatewayhub setup --rotate` would MINT a new pair and lock every
            client out:
              vike-trader secrets copy-hub-keys --from-settings-dir /srv/a/settings --dry-run
              vike-trader secrets copy-hub-keys --from-settings-dir /srv/a/settings
            DIR is a settings DIRECTORY holding rows/settings.db and db/keys.db
            (db/vike.db before the split), never a file: no key
            file, export or dump is read or written. The source is opened
            READ-ONLY and only its hub_key table is read — never a venue
            credential, and never a name decision 0288 retired (a person signs
            with its own device key). A key this store already holds with the
            SAME value is left alone; one it holds with a DIFFERENT value is
            REFUSED, naming
            it, until you say --replace — which ROTATES the key every client of
            that service signs with. Prints key NAMES and counts, never a value.
            Needs a settings DATABASE on both sides
  ibc-start LAUNCH the IB Gateway's IBC with its login taken from the settings
            database: reads IBKR_DEMO_USERNAME / IBKR_DEMO_PASSWORD (deployment
            names, written with `secrets set NAME`) and runs
            <root>/ibc/scripts/ibcstart.sh with them as its --user= / --pw=
            words. ⚠ IBC accepts a login only from a file or from argv, and the
            owner chose argv: the pair is VISIBLE in `ps` for as long as the
            gateway runs on this box. The verb itself prints, logs, journals and
            errors with NO value, and no script holds one in a variable. Runs
            that one script and no other command, waits for it, exits with its
            verdict; start-gateway.sh calls it. --tier demo|live (default demo)
            picks the account: demo is the DEMO (paper) account; live is the
            REAL-MONEY account — it reads IBKR_LIVE_USERNAME / IBKR_LIVE_PASSWORD,
            runs ibcstart.sh with --mode=live, the LIVE ini (ibc/config-live.ini)
            and its own settings directory (<root>/jts-live), so it is a SECOND
            gateway beside the demo one. FIRST, before any value is read, it
            refuses unless the IBKR session the settings database states is
            (socket, <its tier>): the tier of the ACTIVE ibkr account rows of
            every label, and venue.ibkr.<tier>.backend (absent = socket). Off,
            a conflict (active rows at demo AND live) and the cpapi product are
            refused naming the rows. Then: absent store, absent or blank names,
            an unreadable store: refused, naming `secrets set`. --check runs
            the session refusal alone (no --root etc., no secret read, nothing
            started) and exits 0 when the pair is this verb's:
              vike-trader secrets ibc-start --root <project>/bin/ibkr-gateway --gateway-version 1050 --java-path <jre>/bin
              vike-trader secrets ibc-start --tier live --root <project>/bin/ibkr-gateway --gateway-version 1050 --java-path <jre>/bin
              vike-trader secrets ibc-start --check
  ibkr-cp-login
            RUN the Client Portal login driver (<project>/bin/ibkr-cpapi/run-login.sh)
            with the tier's pair in ITS ENVIRONMENT as IBKR_CP_USER / IBKR_CP_PASS —
            the child's environment and nowhere else — and PAPER=1 for demo. It
            runs that one script and no other command, so it cannot be turned
            into a way to show a value. Waits for it (KEEPALIVE=1 holds the
            session), exits with its verdict. Same refusals and --check as
            ibc-start, for the (cpapi, <its tier>) session. --tier live reads
            the LIVE pair, leaves PAPER UNSET and logs in ONCE, waiting for the
            phone (IBKR Mobile) approval; it is never retried:
              vike-trader secrets ibkr-cp-login
              vike-trader secrets ibkr-cp-login --tier live
              vike-trader secrets ibkr-cp-login --check
the account table is its own group now: `vike-trader account --help`";

/// The prose half of `account --help`: what each sub-verb does, with its refusals and examples.
/// The usage line and the option table are `clap`'s, derived from the grammar in `grammar.rs`.
pub(super) const ACCOUNT_LONG_ABOUT: &str = "\
subcommands:
  ls        print the ACCOUNT TABLE of the settings database — one row per
            account, with the ID that identifies it, its VENUE, TIER and
            LABEL, the VENUE ACCOUNT ID it names if it names one yet, and the
            CREDENTIAL KEY NAMES that row owns. Two accounts of one venue at
            one tier are told apart by their LABELS (dukascopy's two demo
            accounts are two labelled rows); the key names are the other thing
            that differs. Key NAMES only — never a value.
            The last column is LAST VERIFIED — when a venue's own handshake
            confirmed that row, or NEVER VERIFIED if none ever has. Spelled out
            rather than left blank on purpose: a row nothing has authenticated
            as and a row that authenticated three weeks ago must not both read
            as fine, which is the failure the column exists to remove.
            ⚠ an `id` is stable for the life of THIS database file: a store
            rebuilt from scratch numbers its rows afresh and carries no venue
            account id across. A box with no store has no such table
            and says so — and it still reports any confirmations a live venue
            has PARKED, naming what it takes to fold them, since that box can
            park exactly as any other does
  add | rename | set-tier | set-exposure | set-leverage | set-margin-mode |
  set-symbol | set-fact | deactivate | activate | rm | copy-credentials
            the lifecycle of an account row — what `ls` only prints. ADD is
            the ONE way an account comes into being: a credential write never
            creates one, and the tier is written here and nowhere else.
              vike-trader account add --venue binance --tier live --label HEDGE
              vike-trader account rename --id 7 --label SWISS
              vike-trader account set-tier --id 7 --tier demo
              vike-trader account set-exposure --id 7 --max-exposure 5000
              vike-trader account set-leverage --id 7 --leverage 10
              vike-trader account set-margin-mode --id 7 --margin-mode Cash
              vike-trader account set-symbol --id 7 BTCUSD
              vike-trader account set-fact --id 7 lane_twin_symbol BTCUSDT.P
              vike-trader account deactivate --id 7
              vike-trader account rm --id 7 --confirm 7
            ⚠ an ACTIVE account trades at its OWN tier, and a RUNNING tradehub
            starts it within a second (one it refused: `vike-trader trade account
            restart <account>` asks again): a row is born active, so ADD,
            ACTIVATE and SET-TIER each ARM it —
            with its credentials, a `live` row is real money. Tier `paper` runs
            it on the paper simulator; DEACTIVATE stops it. Two ACTIVE rows of one
            venue and label at demo AND live trade neither: that account does not
            run until one of them is deactivated. So ADD, RENAME and ACTIVATE
            refuse a second ACTIVE row of a venue under one label, at any tier
            (no label counts as DEFAULT), naming the row it clashes with.
            SET-EXPOSURE caps this one account's exposure (the tighter of it
            and policy.account_positions_value_max wins); `none` clears the cap.
            SET-LEVERAGE states the leverage this one account's engine sizes
            its orders against (hyperliquid; bybit, okx and binance at tier
            demo only, whole numbers, and there the bridge also POSTS it to the
            venue at the start; the venue must confirm it, else the engine
            stays at 1x); `none` clears it. It binds when the account's engine
            next starts: `vike-trader trade account restart <account> --engine`
            (only while it holds nothing). It moves no exposure cap.
            SET-MARGIN-MODE says whether the account is a CASH account: `Cash`
            books every symbol its engine trades `Cash` at 1x, in live and in
            paper (no short; a perpetual or a future does not mount and is not
            admitted, a binance account's perpetual lane twin included). A buy
            past the cash is refused by the engine on paper always, and on live
            only from flat: once a first buy has filled, a second one is refused
            only by the broker (decision 0338's known gap). `Cross` keeps the
            venue's own marks, and `none` clears it. `Isolated` is no account's
            mode. It binds when the account's engine next starts.
            SET-SYMBOL states the instrument the account's engine is mounted on
            (a strategy mount that names a LABELLED account still decides),
            spelled as the venue's engine names it — BTCUSD, bybit's inverse
            perpetual. EVERY account states one, the unlabelled one included: an
            account that states none does NOT RUN, and no symbol is ever chosen
            for it. `none` clears it. Refused by name on a venue whose engine is
            mounted on no symbol (polymarket). It binds when the account's engine
            next starts; a running tradehub starts an account that did not run
            for want of it once the row is written.
            SET-FACT states one fact of how the account's engine is mounted:
            lane_twin_symbol (the symbol of the lane twin an unlabelled row
            derives, on the twin's lane: binance's .P), currency_symbol (the
            pair the engine moves to once the venue states a currency its own
            symbol does not count in: fxcm's pound account's EURGBP), and
            fallback_symbol with fallback_symbol_expiry and
            fallback_symbol_currency (the epic whose wire words IG writes when
            its table cannot be read), and account_currency (the currency a
            paper account's money is in: USD books a USD-based pair such as
            USDJPY in dollars at the pair's own price). `none` clears one.
            ⚠ SET-TIER moves a row between paper/demo/live — the cure for an
            account added at the wrong --tier. The row's credentials are filed
            against its id and MOVE WITH IT: a running tradehub stops the old
            tier's engine and starts the account at the new tier.
            ⚠ RM is refused while the row still owns credentials, naming
            them by key NAME (never a value), and it needs --confirm equal to
            the id. DEACTIVATE is the reversible act and the one to reach for:
            every consumer already reads active=0 exactly as it reads a
            deleted row, and the row survives as evidence. A running tradehub
            stops a deactivated account within a second (its own resting orders
            cancelled; close its position first).
            COPY-CREDENTIALS puts every credential field account N holds onto a
            SECOND account row of the SAME venue and tier, inside the store —
            nobody sees, pastes or files a value, and none is printed (field
            NAMES and counts only); it is journalled by name:
              vike-trader account copy-credentials --from-id 4 --to-id 9 --confirm 9 --dry-run
              vike-trader account copy-credentials --from-id 4 --to-id 9 --confirm 9
            Refused: the same id twice, two venues, two tiers (a demo key never
            lands on a live row, nor the reverse), a source holding no field,
            and a field the destination already holds — unless --replace, which
            replaces exactly those fields and touches none of its others.
            --confirm must equal --to-id. An ACTIVE destination with a complete
            key set starts trading on a running tradehub within a second.
            Rehearse any of them with --dry-run. Needs a settings DATABASE
  set-book  write ONE account row's venue_account_id — the identifier the VENUE
            itself answers with, for one that is in no key and derivable from
            nothing (today: dukascopy's two demo accounts, which are two rows
            of one venue at one tier and differ ONLY by id):
              vike-trader account set-book --id 7 --venue-account-id 1234567
            (1234567 is a made-up example — the real one comes from the venue.)
            Both values are named FLAGS so they cannot be swapped, and it prints
            the store, the row and the row's credential keys before it changes
            anything. A row that already names a DIFFERENT venue account id is
            REFUSED — it decides which BROKER an order routes to — until you
            say --replace. `--clear` puts a row's venue account id back to
            not-yet-known. Several rows may name one venue account (one per
            strategy, each with its own label). Rehearse with --dry-run.
            Needs a settings DATABASE: with none there is no account table
  confirm   FOLD what the venues themselves said. A live venue authenticates and
            its handshake carries the account id the venue knows these
            credentials as; the daemon PARKS that in
            <project>/settings/state/account-confirmations.json because its
            sandbox cannot write the settings database. This folds them:
              vike-trader account confirm --dry-run
              vike-trader account confirm
            A row whose venue account id is not yet known LEARNS it and is
            stamped verified. A row that already names the same one keeps it
            and is stamped verified — which is the point: last_verified_at is
            how `never verified` stops looking like `verified three weeks ago`.
            ⚠ A row the venue DISAGREES with is written NOT AT ALL — neither the
            venue account id nor the timestamp — and reported: the store says one
            account and the venue says another. Resolve that one by hand with
            set-book --replace after checking the venue, never by folding blind.
            Needs a settings DATABASE: with none there is no account table";
