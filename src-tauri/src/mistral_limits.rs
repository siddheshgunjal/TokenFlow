//! Pure response parsing for the Mistral Standard / Admin / Cookie lanes
//! (implementation plan §4.4). Every function here is pure — raw JSON/HTML
//! input to typed output — so the whole lane surface is unit-testable without
//! network access. HTTP execution and persistence live in `mistral_billing`.
//!
//! Lenient parsing contract: Mistral's OpenAPI examples show stringified
//! decimals, so every monetary/percentage field accepts JSON numbers AND
//! numeric strings (`"42.5"`, `"300"`). Epochs accept unix seconds, unix
//! milliseconds, and RFC-3339 strings.

use serde_json::Value;

use crate::models::MistralLimitWindowStored;

const FIVE_HOUR_SECS: i64 = 18_000;
const WEEKLY_SECS: i64 = 604_800;
const MONTHLY_SECS: i64 = 2_592_000;

// ============================================================================
// Lenient JSON helpers
// ============================================================================

/// Accepts JSON numbers and numeric strings (`"42.5"`, `"300"`).
pub fn json_f64(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

pub fn json_i64(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

pub fn json_bool(value: Option<&Value>) -> Option<bool> {
    match value? {
        Value::Bool(flag) => Some(*flag),
        Value::Number(number) => number.as_i64().map(|n| n != 0),
        Value::String(text) => match text.trim() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn json_str(value: Option<&Value>) -> Option<String> {
    value?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Unix seconds from a number (s or ms), numeric string, or RFC-3339 string.
fn parse_epoch(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    if let Some(number) = value.as_i64() {
        return Some(normalize_epoch(number));
    }
    if let Some(text) = value.as_str() {
        let text = text.trim();
        if let Ok(epoch) = text.parse::<i64>() {
            return Some(normalize_epoch(epoch));
        }
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(text) {
            return Some(dt.timestamp());
        }
    }
    None
}

fn normalize_epoch(epoch: i64) -> i64 {
    if epoch > 1_000_000_000_000 {
        epoch / 1000
    } else {
        epoch
    }
}

// ============================================================================
// Budgets (`/v1/billing/budget`, Flight records, trpc records)
// ============================================================================

/// One included budget (API or Vibe) with derived used/remaining amounts.
#[derive(Debug, Clone, PartialEq)]
pub struct BudgetInfo {
    pub initial: f64,
    pub used: f64,
    pub used_pct: f64,
    pub remaining: f64,
    pub resets_at: Option<i64>,
    pub currency: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct BudgetPayload {
    pub api: Option<BudgetInfo>,
    pub vibe: Option<BudgetInfo>,
}

/// Parses one budget object. `initial_budget` is required; the usage
/// percentage falls back to `used`/`limit` amounts when present.
pub fn parse_budget_info(value: &Value) -> Option<BudgetInfo> {
    let initial = json_f64(value.get("initial_budget")).or_else(|| json_f64(value.get("limit")))?;
    let used_pct = json_f64(value.get("usage_percentage"))
        .or_else(|| json_f64(value.get("used_percentage")))
        .or_else(|| json_f64(value.get("percentage")))
        .unwrap_or_else(|| {
            let used = json_f64(value.get("used"));
            let limit = json_f64(value.get("limit"));
            match (used, limit) {
                (Some(used_amt), Some(limit_amt)) if limit_amt > 0.0 => {
                    used_amt / limit_amt * 100.0
                }
                _ => 0.0,
            }
        });
    let used = json_f64(value.get("used")).unwrap_or_else(|| initial * used_pct / 100.0);
    Some(BudgetInfo {
        initial,
        used,
        used_pct,
        remaining: (initial - used).max(0.0),
        resets_at: parse_epoch(value.get("reset_at"))
            .or_else(|| parse_epoch(value.get("resets_at"))),
        currency: json_str(value.get("currency")),
    })
}

/// Parses a `/v1/billing/budget` body into the `api_budget` + `vibe_budget`
/// payloads.
pub fn parse_budget(body: &Value) -> BudgetPayload {
    BudgetPayload {
        api: body
            .get("api_budget")
            .filter(|v| v.is_object())
            .and_then(parse_budget_info),
        vibe: body
            .get("vibe_budget")
            .filter(|v| v.is_object())
            .and_then(parse_budget_info),
    }
}

// ============================================================================
// Vibe quota windows
// ============================================================================

struct WindowSpec {
    id: &'static str,
    kind: &'static str,
    label: &'static str,
    secs: i64,
    sort: i64,
}

const SPEC_5H: WindowSpec = WindowSpec {
    id: "vibe_5h",
    kind: "five_hour",
    label: "5 hours",
    secs: FIVE_HOUR_SECS,
    sort: 0,
};
const SPEC_WEEK: WindowSpec = WindowSpec {
    id: "vibe_week",
    kind: "weekly",
    label: "Weekly",
    secs: WEEKLY_SECS,
    sort: 1,
};
const SPEC_MONTH: WindowSpec = WindowSpec {
    id: "vibe_month",
    kind: "monthly",
    label: "Monthly",
    secs: MONTHLY_SECS,
    sort: 2,
};

/// Plan §4.4 window mapping: `5h` → vibe_5h, `week` → vibe_week,
/// `month`/`seat_month` → vibe_month. Unknown names are skipped.
fn window_spec_for(name: &str) -> Option<WindowSpec> {
    match name {
        "5h" => Some(SPEC_5H),
        "week" => Some(SPEC_WEEK),
        "month" | "seat_month" => Some(SPEC_MONTH),
        _ => None,
    }
}

/// Maps a `vibe_budget` object to stored quota windows. Prefers `windows[]`;
/// when it is absent or empty, synthesizes `vibe_month` from the budget's
/// own `usage_percentage` / `initial_budget` / `currency` / `reset_at`.
/// Returns `None` only when the object itself is not usable.
pub fn map_vibe_windows(
    vibe_budget: &Value,
    source: &str,
    now: i64,
) -> Option<Vec<MistralLimitWindowStored>> {
    if !vibe_budget.is_object() {
        return None;
    }
    let mut windows = Vec::new();
    if let Some(entries) = vibe_budget.get("windows").and_then(|v| v.as_array()) {
        for entry in entries {
            let Some(name) = entry.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(spec) = window_spec_for(name) else {
                continue;
            };
            if let Some(window) = window_from_entry(entry, &spec, vibe_budget, source, now) {
                windows.push(window);
            }
        }
    }
    if windows.is_empty() {
        // No usable window entries: synthesize `vibe_month` from the budget's
        // own fields, or report the object as unusable.
        return parse_budget_info(vibe_budget)
            .map(|info| vec![synthesized_month(&info, source, now)]);
    }
    Some(windows)
}

fn window_from_entry(
    entry: &Value,
    spec: &WindowSpec,
    vibe_budget: &Value,
    source: &str,
    now: i64,
) -> Option<MistralLimitWindowStored> {
    let used_pct = json_f64(entry.get("usage_percentage"))
        .or_else(|| json_f64(entry.get("used_percentage")))
        .or_else(|| json_f64(entry.get("percentage")))?;
    let used_amount = json_f64(entry.get("used_amount")).or_else(|| json_f64(entry.get("used")));
    let limit_amount = json_f64(entry.get("limit_amount"))
        .or_else(|| json_f64(entry.get("initial_budget")))
        .or_else(|| json_f64(entry.get("limit")));
    let currency =
        json_str(entry.get("currency")).or_else(|| json_str(vibe_budget.get("currency")));
    Some(MistralLimitWindowStored {
        window_id: spec.id.to_string(),
        window_kind: spec.kind.to_string(),
        scope: "vibe".to_string(),
        label: spec.label.to_string(),
        sort_order: spec.sort,
        window_secs: spec.secs,
        used_percent: used_pct.clamp(0.0, 100.0),
        used_amount,
        limit_amount,
        currency,
        counts_for: json_str(entry.get("counts_for")),
        resets_at: parse_epoch(entry.get("resets_at")),
        reset_description: json_str(entry.get("reset_description")),
        show_meter: true,
        source: source.to_string(),
        status: "ok".to_string(),
        sampled_at: now,
    })
}

fn synthesized_month(info: &BudgetInfo, source: &str, now: i64) -> MistralLimitWindowStored {
    MistralLimitWindowStored {
        window_id: SPEC_MONTH.id.to_string(),
        window_kind: SPEC_MONTH.kind.to_string(),
        scope: "vibe".to_string(),
        label: SPEC_MONTH.label.to_string(),
        sort_order: SPEC_MONTH.sort,
        window_secs: SPEC_MONTH.secs,
        used_percent: info.used_pct.clamp(0.0, 100.0),
        used_amount: Some(info.used),
        limit_amount: Some(info.initial),
        currency: info.currency.clone(),
        counts_for: None,
        resets_at: info.resets_at,
        reset_description: None,
        show_meter: true,
        source: source.to_string(),
        status: "ok".to_string(),
        sampled_at: now,
    }
}

// ============================================================================
// Spending limits, blocks, subscription, identity
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
pub struct BlockInfo {
    pub reason: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct SpendingPayload {
    pub api_keys: Option<Value>,
    pub user_limits: Option<Value>,
    pub blocked_api: Option<BlockInfo>,
    pub blocked_vibe: Option<BlockInfo>,
}

impl SpendingPayload {
    pub fn has_data(&self) -> bool {
        self.api_keys.is_some()
            || self.user_limits.is_some()
            || self.blocked_api.is_some()
            || self.blocked_vibe.is_some()
    }
}

/// Parses `/v1/billing/spending-limits/me`: `api_keys[]` + `user.limits[]`
/// plus the `blocked.api` / `blocked.vibe` reason+message alerts.
pub fn parse_spending_limits(body: &Value) -> SpendingPayload {
    let block = |pointer: &str| -> Option<BlockInfo> {
        let value = body.pointer(pointer)?;
        Some(BlockInfo {
            reason: json_str(value.get("reason")),
            message: json_str(value.get("message")),
        })
    };
    SpendingPayload {
        api_keys: body.get("api_keys").cloned(),
        user_limits: body.pointer("/user/limits").cloned(),
        blocked_api: block("/blocked/api"),
        blocked_vibe: block("/blocked/vibe"),
    }
}

/// Merges the Standard spending payload with the Admin lane's org/workspace
/// limits into the single `spending_limits_json` column value.
pub fn spending_limits_json(
    standard: &SpendingPayload,
    admin_org_limits: Option<&Value>,
) -> Option<String> {
    let mut map = serde_json::Map::new();
    let mut any = false;
    if let Some(api_keys) = &standard.api_keys {
        map.insert("api_keys".to_string(), api_keys.clone());
        any = true;
    }
    if let Some(user_limits) = &standard.user_limits {
        map.insert("user_limits".to_string(), user_limits.clone());
        any = true;
    }
    if let Some(org_limits) = admin_org_limits {
        map.insert("org_limits".to_string(), org_limits.clone());
        any = true;
    }
    if !any {
        return None;
    }
    serde_json::to_string(&Value::Object(map)).ok()
}

#[derive(Debug, Clone, Default)]
pub struct PlanInfo {
    pub plan_name: Option<String>,
    pub enterprise: bool,
    pub payg_enabled: bool,
    pub vibe_payg_enabled: bool,
}

/// Lenient `/v1/billing/subscription` mapping. All fields are optional; a
/// missing response simply yields the defaults.
pub fn parse_subscription(body: &Value) -> PlanInfo {
    let plan_name = json_str(body.get("plan_name"))
        .or_else(|| json_str(body.get("plan")))
        .or_else(|| json_str(body.get("tier")));
    let enterprise = json_bool(body.get("enterprise")).unwrap_or_else(|| {
        plan_name
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case("enterprise"))
    });
    PlanInfo {
        plan_name,
        enterprise,
        payg_enabled: json_bool(body.get("payg_enabled"))
            .or_else(|| json_bool(body.get("pay_as_you_go_enabled")))
            .unwrap_or(false),
        vibe_payg_enabled: json_bool(body.get("vibe_payg_enabled"))
            .or_else(|| json_bool(body.get("vibe_pay_as_you_go_enabled")))
            .unwrap_or(false),
    }
}

#[derive(Debug, Clone, Default)]
pub struct Identity {
    pub email: Option<String>,
    pub org_id: Option<String>,
    pub org_name: Option<String>,
    pub workspace_name: Option<String>,
}

/// Best-effort `/v1/whoami` enrichment; never fails the poll. The gateway
/// nests identity under `principal`/`organization`/`workspace` objects;
/// flat top-level keys are kept as fallbacks for older response shapes.
pub fn parse_whoami(body: &Value) -> Identity {
    let org = body.get("organization").filter(|v| v.is_object());
    let principal = body.get("principal").filter(|v| v.is_object());
    let workspace = body.get("workspace").filter(|v| v.is_object());
    Identity {
        email: json_str(body.get("email"))
            .or_else(|| json_str(body.get("user_email")))
            .or_else(|| principal.and_then(|p| json_str(p.get("email"))))
            .or_else(|| principal.and_then(|p| json_str(p.get("user_email")))),
        org_id: json_str(body.get("organization_id"))
            .or_else(|| json_str(body.get("org_id")))
            .or_else(|| org.and_then(|org| json_str(org.get("id")))),
        org_name: json_str(body.get("organization_name"))
            .or_else(|| json_str(body.get("org_name")))
            .or_else(|| org.and_then(|org| json_str(org.get("name")))),
        workspace_name: json_str(body.get("workspace_name"))
            .or_else(|| workspace.and_then(|w| json_str(w.get("name")))),
    }
}

// ============================================================================
// Admin lane payloads
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
pub struct AdminCap {
    pub limit: Option<f64>,
    pub used: Option<f64>,
    pub no_limit: Option<bool>,
    pub reached: Option<bool>,
    pub currency: Option<String>,
    pub payment_failure: Option<bool>,
}

/// Parses `/v1/admin/spending-cap`: `limits.completion.*` counters plus the
/// cap currency and the last-payment-failure flag.
pub fn parse_spending_cap(body: &Value) -> Option<AdminCap> {
    let completion = body
        .get("limits")
        .and_then(|limits| limits.get("completion"))?;
    Some(AdminCap {
        limit: json_f64(completion.get("usage_limit")),
        used: json_f64(completion.get("total_usage")),
        no_limit: json_bool(completion.get("no_monthly_limit")),
        reached: json_bool(completion.get("monthly_limit_reached")),
        currency: json_str(body.get("currency")),
        payment_failure: json_bool(body.get("last_payment_failure")),
    })
}

/// Parses `/v1/admin/rate-limit`: `requests_per_second` plus the per-model
/// token limits (serialized for the details view).
pub fn parse_rate_limit(body: &Value) -> (Option<i64>, Option<String>) {
    let rps = json_i64(body.get("requests_per_second"));
    // Store the whole (object) body so the UI can inspect per-model limits.
    let json = body
        .as_object()
        .filter(|obj| !obj.is_empty())
        .and_then(|v| serde_json::to_string(v).ok());
    (rps, json)
}

fn find_seat_array(value: &Value) -> Option<&Value> {
    if value.is_array() {
        return Some(value);
    }
    ["data", "items", "seats", "results"]
        .iter()
        .find_map(|key| value.get(*key).filter(|v| v.is_array()))
}

fn seat_is_unassigned(seat: &Value) -> bool {
    ![
        "user",
        "email",
        "user_email",
        "assigned_to",
        "assigned_user",
    ]
    .iter()
    .any(|key| {
        seat.get(*key)
            .filter(|v| !v.is_null())
            .is_some_and(|v| !matches!(v, Value::String(s) if s.trim().is_empty()))
    })
}

/// Parses `/v1/admin/budget/seats?page=1&page_size=25` into a compact summary
/// (total seats, unassigned seats, per-seat records). Falls back to the raw
/// body when no seat array is recognizable.
pub fn parse_seat_summary(body: &Value) -> Option<String> {
    let seats = find_seat_array(body)?;
    let seats = seats.as_array()?;
    let mut map = serde_json::Map::new();
    map.insert("total_seats".to_string(), Value::from(seats.len() as i64));
    map.insert(
        "unassigned_seats".to_string(),
        Value::from(seats.iter().filter(|seat| seat_is_unassigned(seat)).count() as i64),
    );
    map.insert("seats".to_string(), Value::Array(seats.clone()));
    serde_json::to_string(&Value::Object(map)).ok()
}

// ============================================================================
// Cookie lane: credits, Next.js Flight scanner, trpc
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
pub struct Credits {
    pub wallet_amount: f64,
    pub credit_notes_amount: f64,
    pub ongoing_usage_balance: f64,
    pub currency: Option<String>,
    /// `wallet_amount + credit_notes_amount - ongoing_usage_balance`. `$0.00`
    /// and negative balances are valid and always persisted.
    pub remaining: f64,
}

/// Parses `admin.mistral.ai/api/billing/credits`. `credit_notes_amount` and
/// `ongoing_usage_balance` default to 0; `wallet_amount` must be present.
pub fn parse_credits(body: &Value) -> Option<Credits> {
    let wallet_amount = json_f64(body.get("wallet_amount"))?;
    let credit_notes_amount = json_f64(body.get("credit_notes_amount")).unwrap_or(0.0);
    let ongoing_usage_balance = json_f64(body.get("ongoing_usage_balance")).unwrap_or(0.0);
    Some(Credits {
        wallet_amount,
        credit_notes_amount,
        ongoing_usage_balance,
        currency: json_str(body.get("currency")),
        remaining: wallet_amount + credit_notes_amount - ongoing_usage_balance,
    })
}

#[derive(Debug, Clone, Default)]
pub struct FlightScan {
    pub api_budget: Option<Value>,
    pub vibe_budget: Option<Value>,
}

const FLIGHT_PUSH_MARKER: &str = "self.__next_f.push(";
const MAX_FLIGHT_CHUNKS: usize = 8192;
const MAX_CANDIDATES_PER_KEY: usize = 16;
const MAX_OBJECT_BYTES: usize = 256 * 1024;
const MAX_OBJECT_DEPTH: usize = 32;

/// Bounded scanner for Next.js Flight payloads embedded in
/// `admin.mistral.ai/subscription` HTML. Extracts the `api_budget` and
/// `vibe_budget` JSON records; rejects ambiguous/conflicting records (two
/// different values for the same key).
pub fn scan_flight_budgets(html: &str) -> FlightScan {
    let mut payloads = extract_flight_chunks(html);
    payloads.truncate(MAX_FLIGHT_CHUNKS);

    let mut api_candidates = Vec::new();
    let mut vibe_candidates = Vec::new();
    let mut sources: Vec<&str> = Vec::with_capacity(payloads.len() + 1);
    sources.push(html);
    sources.extend(payloads.iter().map(String::as_str));
    for text in sources {
        collect_candidates(text, "\"api_budget\"", &mut api_candidates);
        collect_candidates(text, "\"vibe_budget\"", &mut vibe_candidates);
    }

    FlightScan {
        api_budget: resolve_conflicts(api_candidates),
        vibe_budget: resolve_conflicts(vibe_candidates),
    }
}

fn resolve_conflicts(candidates: Vec<Value>) -> Option<Value> {
    let mut iter = candidates.into_iter();
    let first = iter.next()?;
    // Ambiguous/conflicting records are rejected rather than guessed.
    if iter.any(|other| other != first) {
        return None;
    }
    Some(first)
}

/// Extracts and unescapes the string payloads of `self.__next_f.push([N,"..."])`
/// chunks (bounded count).
fn extract_flight_chunks(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = html;
    while out.len() < MAX_FLIGHT_CHUNKS {
        let Some(offset) = rest.find(FLIGHT_PUSH_MARKER) else {
            break;
        };
        let after = &rest[offset + FLIGHT_PUSH_MARKER.len()..];
        let Some((payload, consumed)) = parse_push_chunk(after) else {
            rest = &rest[offset + FLIGHT_PUSH_MARKER.len()..];
            continue;
        };
        out.push(payload);
        rest = &after[consumed..];
    }
    out
}

/// Parses `[N,"<escaped string>"]` starting at `after` (which begins at `[`).
/// Returns the unescaped payload and the number of bytes consumed.
fn parse_push_chunk(after: &str) -> Option<(String, usize)> {
    let bytes = after.as_bytes();
    if bytes.first() != Some(&b'[') {
        return None;
    }
    let mut i = 1;
    let number_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == number_start {
        return None;
    }
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i) != Some(&b',') {
        return None;
    }
    i += 1;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i) != Some(&b'"') {
        return None;
    }
    i += 1;
    let start = i;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => break,
            _ => i += 1,
        }
    }
    if i >= bytes.len() {
        return None;
    }
    Some((unescape_js_string(&after[start..i]), i + 1))
}

fn unescape_js_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('b') => out.push('\u{0008}'),
            Some('f') => out.push('\u{000C}'),
            Some('u') => {
                let mut code = 0u32;
                let mut digits = 0;
                while digits < 4 {
                    let Some(next) = chars.next() else { break };
                    let Some(digit) = next.to_digit(16) else {
                        break;
                    };
                    code = code * 16 + digit;
                    digits += 1;
                }
                if let Some(decoded) = char::from_u32(code) {
                    out.push(decoded);
                }
            }
            Some(other) => out.push(other),
            None => break,
        }
    }
    out
}

/// Finds every `"key":{...}` record after occurrences of `marker`, parses the
/// balanced object, and collects up to [`MAX_CANDIDATES_PER_KEY`] values.
fn collect_candidates(text: &str, marker: &str, out: &mut Vec<Value>) {
    let bytes = text.as_bytes();
    let mut from = 0;
    while out.len() < MAX_CANDIDATES_PER_KEY {
        let Some(relative) = text[from..].find(marker) else {
            break;
        };
        let pos = from + relative;
        let mut i = pos + marker.len();
        while i < bytes.len() && (bytes[i] == b':' || bytes[i].is_ascii_whitespace()) {
            i += 1;
        }
        if bytes.get(i) == Some(&b'{') {
            if let Some(object) = balanced_object(text, i) {
                if let Ok(value) = serde_json::from_str::<Value>(object) {
                    out.push(value);
                }
            }
        }
        from = pos + marker.len();
    }
}

/// Returns the balanced `{...}` substring starting at `start`, respecting
/// JSON strings/escapes, with bounded depth and length.
fn balanced_object(text: &str, start: usize) -> Option<&str> {
    let bytes = text.as_bytes();
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escaped = false;
    let mut i = start;
    while i < bytes.len() && i - start < MAX_OBJECT_BYTES {
        let byte = bytes[i];
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
        } else {
            match byte {
                b'"' => in_string = true,
                b'{' => {
                    depth += 1;
                    if depth > MAX_OBJECT_DEPTH as i32 {
                        return None;
                    }
                }
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(&text[start..=i]);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

/// Finds the Vibe usage record inside a tRPC batch response (`[{"result":
/// {"data": {...}}}]` or a bare object): the first object carrying `windows`
/// or both `usage_percentage` and `initial_budget`.
pub fn parse_trpc_vibe_usage(body: &Value) -> Option<Value> {
    find_vibe_usage(body, 0)
}

fn find_vibe_usage(value: &Value, depth: usize) -> Option<Value> {
    if depth > 8 {
        return None;
    }
    if value.is_object() {
        let looks_like_budget = value.get("windows").is_some_and(|v| v.is_array())
            || (value.get("usage_percentage").is_some() && value.get("initial_budget").is_some());
        if looks_like_budget {
            return Some(value.clone());
        }
        if let Some(map) = value.as_object() {
            return map
                .values()
                .find_map(|child| find_vibe_usage(child, depth + 1));
        }
    }
    if let Some(array) = value.as_array() {
        return array
            .iter()
            .find_map(|child| find_vibe_usage(child, depth + 1));
    }
    None
}

// ============================================================================
// Lane error classification
// ============================================================================

/// One lane's failure classification. `Challenge` is the Cloudflare
/// `cf-mitigated: challenge` state; `Empty` is a 2xx response with no usable
/// payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaneError {
    Unauthorized,
    RateLimited,
    Challenge,
    Http { status: u16 },
    Network,
    Empty,
}

impl LaneError {
    pub fn kind_label(&self) -> &'static str {
        match self {
            Self::Unauthorized => "unauthorized",
            Self::RateLimited => "rate_limited",
            Self::Challenge => "unavailable",
            Self::Http { .. } => "unavailable",
            Self::Network => "network",
            Self::Empty => "empty",
        }
    }
}

/// Cookie-lane HTTP classification (plan §4.4): HTTP 3xx → `Unauthorized`
/// (expired cookie), `cf-mitigated: challenge` → `Challenge` (Cloudflare
/// challenge), 429 → `RateLimited`, 401/403 → `Unauthorized`. `None` means
/// the response was acceptable (2xx).
pub fn classify_cookie_status(status: u16, cf_mitigated_challenge: bool) -> Option<LaneError> {
    if cf_mitigated_challenge {
        return Some(LaneError::Challenge);
    }
    Some(match status {
        300..=399 | 401 | 403 => LaneError::Unauthorized,
        429 => LaneError::RateLimited,
        200..=299 => return None,
        other => LaneError::Http { status: other },
    })
}

/// API-lane HTTP classification: 401/403 → `Unauthorized`, 429 →
/// `RateLimited`, other non-2xx → `Http`. `None` means acceptable.
pub fn classify_api_status(status: u16) -> Option<LaneError> {
    Some(match status {
        401 | 403 => LaneError::Unauthorized,
        429 => LaneError::RateLimited,
        200..=299 => return None,
        other => LaneError::Http { status: other },
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeErrorKind {
    /// 401/403 from every configured lane: the credentials were rejected.
    AuthRejected,
    /// Any lane answered 429.
    RateLimited,
    /// Cloudflare challenge (or an otherwise unusable endpoint).
    Unavailable,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeError {
    pub kind: MergeErrorKind,
    /// User-facing message. Contains the UI classification keywords
    /// (`unauthorized`/`401`/`403`, `rate`, `challenge`) so
    /// `mistral::classify_error_status` maps it correctly.
    pub message: String,
}

fn is_auth_error(err: &LaneError) -> bool {
    matches!(err, LaneError::Unauthorized) || matches!(err, LaneError::Http { status: 401 | 403 })
}

/// Classifies a poll where every configured lane failed (plan §4.4):
/// 401/403 → auth rejected, 429 → rate limited, Cloudflare challenge →
/// unavailable, otherwise the first actionable HTTP/network error.
pub fn classify_total_failure(errors: &[LaneError]) -> MergeError {
    if errors.is_empty() {
        return MergeError {
            kind: MergeErrorKind::Other,
            message: "Mistral returned no usable billing data.".to_string(),
        };
    }
    if errors.iter().all(is_auth_error) {
        return MergeError {
            kind: MergeErrorKind::AuthRejected,
            message: "Mistral rejected the credentials (auth rejected, HTTP 401/403).".to_string(),
        };
    }
    if errors.contains(&LaneError::RateLimited) {
        return MergeError {
            kind: MergeErrorKind::RateLimited,
            message: "Mistral rate limited the billing refresh (HTTP 429).".to_string(),
        };
    }
    if errors.contains(&LaneError::Challenge) {
        return MergeError {
            kind: MergeErrorKind::Unavailable,
            message: "Mistral billing is unavailable (Cloudflare challenge).".to_string(),
        };
    }
    let first = &errors[0];
    let message = match first {
        LaneError::Http { status } => {
            format!("The Mistral billing endpoint returned HTTP {status}.")
        }
        LaneError::Network => "Could not reach the Mistral billing endpoints.".to_string(),
        LaneError::Empty => "Mistral returned no usable billing data.".to_string(),
        LaneError::Unauthorized => "Mistral rejected the credentials (HTTP 401/403).".to_string(),
        LaneError::RateLimited => "Mistral rate limited the billing refresh.".to_string(),
        LaneError::Challenge => {
            "Mistral billing is unavailable (Cloudflare challenge).".to_string()
        }
    };
    MergeError {
        kind: MergeErrorKind::Other,
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- lenient budget + spending-limits parsing ---------------------------

    #[test]
    fn budget_parses_numbers_and_stringified_decimals() {
        let numeric = serde_json::json!({
            "api_budget": { "initial_budget": 100, "usage_percentage": 12.5, "currency": "EUR", "reset_at": 1_800_000_000 },
            "vibe_budget": { "initial_budget": 50, "usage_percentage": 3, "currency": "EUR", "reset_at": "2027-01-01T00:00:00Z" },
        });
        let payload = parse_budget(&numeric);
        let api = payload.api.expect("api");
        assert_eq!(api.initial, 100.0);
        assert_eq!(api.used, 12.5);
        assert_eq!(api.remaining, 87.5);
        assert_eq!(api.used_pct, 12.5);
        assert_eq!(api.resets_at, Some(1_800_000_000));
        assert_eq!(api.currency.as_deref(), Some("EUR"));
        let vibe = payload.vibe.expect("vibe");
        assert_eq!(vibe.initial, 50.0);
        assert_eq!(vibe.used_pct, 3.0);
        assert!(vibe.resets_at.is_some());

        // Stringified decimals ("42.5", "300") parse identically.
        let stringified = serde_json::json!({
            "api_budget": { "initial_budget": "300", "usage_percentage": "42.5", "currency": "USD" },
        });
        let api = parse_budget(&stringified).api.expect("api");
        assert_eq!(api.initial, 300.0);
        assert_eq!(api.used_pct, 42.5);
        assert!((api.used - 127.5).abs() < 1e-9);
        assert!((api.remaining - 172.5).abs() < 1e-9);

        // Millisecond epochs normalize to seconds.
        let millis = serde_json::json!({ "api_budget": { "initial_budget": 10, "reset_at": 1_800_000_000_000_i64 } });
        assert_eq!(
            parse_budget(&millis).api.expect("api").resets_at,
            Some(1_800_000_000)
        );
    }

    #[test]
    fn spending_limits_parses_lenient_and_extracts_blocks() {
        let body = serde_json::json!({
            "api_keys": [ { "name": "default", "usage_percentage": "12" } ],
            "user": { "limits": [ { "kind": "monthly", "amount": "100" } ] },
            "blocked": {
                "api": { "reason": "budget_exceeded", "message": "API budget reached" },
                "vibe": { "reason": "seat_blocked", "message": "Seat blocked by admin" },
            },
        });
        let payload = parse_spending_limits(&body);
        assert!(payload.api_keys.is_some());
        assert!(payload.user_limits.is_some());
        assert_eq!(
            payload
                .blocked_api
                .as_ref()
                .expect("api block")
                .reason
                .as_deref(),
            Some("budget_exceeded")
        );
        assert_eq!(
            payload
                .blocked_vibe
                .as_ref()
                .expect("vibe block")
                .message
                .as_deref(),
            Some("Seat blocked by admin")
        );
        assert!(payload.has_data());

        // Missing blocked section is not an error.
        let plain = parse_spending_limits(&serde_json::json!({ "api_keys": [] }));
        assert!(plain.blocked_api.is_none());
        assert!(plain.has_data());
        assert!(!parse_spending_limits(&serde_json::json!({})).has_data());

        // Merged spending json carries standard + admin parts.
        let merged = spending_limits_json(
            &payload,
            Some(&serde_json::json!([ { "scope": "org", "limit": "500" } ])),
        )
        .expect("merged");
        let parsed: Value = serde_json::from_str(&merged).expect("json");
        assert!(parsed.get("api_keys").is_some());
        assert!(parsed.get("user_limits").is_some());
        assert!(parsed.get("org_limits").is_some());
        assert!(spending_limits_json(&SpendingPayload::default(), None).is_none());
    }

    // -- vibe window mapping -------------------------------------------------

    #[test]
    fn vibe_windows_map_5h_week_month_seat_month() {
        let budget = serde_json::json!({
            "usage_percentage": "10",
            "initial_budget": "100",
            "currency": "EUR",
            "windows": [
                { "name": "5h", "usage_percentage": "20", "resets_at": 1_800_000_000, "counts_for": "user", "used_amount": "2", "limit_amount": "10", "currency": "EUR" },
                { "name": "week", "usage_percentage": "30", "resets_at": 1_800_100_000, "counts_for": "customer" },
                { "name": "month", "usage_percentage": "40", "resets_at": 1_800_200_000, "counts_for": "seat" },
                { "name": "seat_month", "usage_percentage": "50", "resets_at": 1_800_300_000 },
                { "name": "unknown_window", "usage_percentage": "99" },
            ],
        });
        let windows = map_vibe_windows(&budget, "standard_api", 1_799_000_000).expect("windows");
        assert_eq!(windows.len(), 4);
        assert_eq!(windows[0].window_id, "vibe_5h");
        assert_eq!(windows[0].window_kind, "five_hour");
        assert_eq!(windows[0].window_secs, FIVE_HOUR_SECS);
        assert_eq!(windows[0].used_percent, 20.0);
        assert_eq!(windows[0].counts_for.as_deref(), Some("user"));
        assert_eq!(windows[0].used_amount, Some(2.0));
        assert_eq!(windows[1].window_id, "vibe_week");
        assert_eq!(windows[1].window_secs, WEEKLY_SECS);
        // month and seat_month both map to vibe_month per plan §4.4.
        assert_eq!(windows[2].window_id, "vibe_month");
        assert_eq!(windows[2].window_secs, MONTHLY_SECS);
        assert_eq!(windows[3].window_id, "vibe_month");
        assert_eq!(windows[3].used_percent, 50.0);
        assert!(windows
            .iter()
            .all(|w| w.source == "standard_api" && w.status == "ok"));
    }

    #[test]
    fn vibe_windows_synthesize_monthly_from_budget_fields() {
        // Empty windows → synthesized vibe_month from the budget fields.
        let budget = serde_json::json!({
            "usage_percentage": "12.5",
            "initial_budget": "200",
            "currency": "EUR",
            "reset_at": 1_800_000_000,
            "windows": [],
        });
        let windows = map_vibe_windows(&budget, "web_cookie", 1_799_000_000).expect("windows");
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].window_id, "vibe_month");
        assert_eq!(windows[0].window_kind, "monthly");
        assert_eq!(windows[0].scope, "vibe");
        assert_eq!(windows[0].used_percent, 12.5);
        assert_eq!(windows[0].used_amount, Some(25.0));
        assert_eq!(windows[0].limit_amount, Some(200.0));
        assert_eq!(windows[0].currency.as_deref(), Some("EUR"));
        assert_eq!(windows[0].resets_at, Some(1_800_000_000));
        assert_eq!(windows[0].source, "web_cookie");

        // No vibe_budget object at all → None (windows untouched).
        assert!(map_vibe_windows(&serde_json::json!({}), "standard_api", 0).is_none());
    }

    // -- cookie lane parsers --------------------------------------------------

    #[test]
    fn credits_handle_zero_and_negative_balances() {
        let body = serde_json::json!({
            "wallet_amount": "25.50",
            "credit_notes_amount": "10",
            "ongoing_usage_balance": "1.25",
            "currency": "EUR",
        });
        let credits = parse_credits(&body).expect("credits");
        assert!((credits.remaining - 34.25).abs() < 1e-9);
        assert_eq!(credits.currency.as_deref(), Some("EUR"));

        // $0.00 is a valid balance.
        let zero = parse_credits(&serde_json::json!({ "wallet_amount": "0.00" })).expect("zero");
        assert_eq!(zero.remaining, 0.0);
        assert_eq!(zero.credit_notes_amount, 0.0);
        assert_eq!(zero.ongoing_usage_balance, 0.0);

        // Negative ongoing usage inflates the remaining balance; a negative
        // wallet is persisted as-is.
        let negative = parse_credits(&serde_json::json!({
            "wallet_amount": "-5.00",
            "ongoing_usage_balance": "3.00",
        }))
        .expect("negative");
        assert_eq!(negative.remaining, -8.0);
        let overdrawn = parse_credits(&serde_json::json!({
            "wallet_amount": "10",
            "ongoing_usage_balance": "25",
        }))
        .expect("overdrawn");
        assert_eq!(overdrawn.remaining, -15.0);

        // Missing wallet_amount → not a credits payload.
        assert!(parse_credits(&serde_json::json!({ "currency": "EUR" })).is_none());
    }

    #[test]
    fn flight_scanner_extracts_budgets_and_rejects_conflicts() {
        let html = r#"<html><head><script>self.__next_f.push([1,"{\"api_budget\":{\"initial_budget\":\"100\",\"usage_percentage\":\"12.5\",\"currency\":\"EUR\"},\"vibe_budget\":{\"initial_budget\":\"50\",\"usage_percentage\":\"3.0\",\"currency\":\"EUR\",\"windows\":[]}}"])</script></head></html>"#;
        let scan = scan_flight_budgets(html);
        let api = scan.api_budget.expect("api_budget record");
        assert_eq!(api["initial_budget"], "100");
        assert_eq!(api["usage_percentage"], "12.5");
        let vibe = scan.vibe_budget.expect("vibe_budget record");
        assert_eq!(vibe["initial_budget"], "50");
        // The extracted records feed the same budget/window parsers.
        assert!(parse_budget_info(&api).is_some());
        assert!(map_vibe_windows(&vibe, "web_cookie", 0).is_some());

        // Conflicting duplicate records are rejected, identical ones accepted.
        let conflicting = r#"<script>self.__next_f.push([1,"{\"api_budget\":{\"initial_budget\":\"100\"}}"])</script><script>self.__next_f.push([1,"{\"api_budget\":{\"initial_budget\":\"200\"}}"])</script>"#;
        assert!(scan_flight_budgets(conflicting).api_budget.is_none());
        let identical = r#"<script>self.__next_f.push([1,"{\"api_budget\":{\"initial_budget\":\"100\"}}"])</script><script>self.__next_f.push([1,"{\"api_budget\":{\"initial_budget\":\"100\"}}"])</script>"#;
        assert!(scan_flight_budgets(identical).api_budget.is_some());

        // Non-Flight inline JSON is also scanned (bounded, no false positives).
        let inline =
            r#"<script>{"api_budget":{"initial_budget":10,"usage_percentage":5}}</script>"#;
        let scan = scan_flight_budgets(inline);
        assert_eq!(scan.api_budget.expect("inline")["initial_budget"], 10);
        assert!(scan.vibe_budget.is_none());

        // Garbage HTML yields nothing.
        let scan = scan_flight_budgets("<html>no budgets here</html>");
        assert!(scan.api_budget.is_none());
        assert!(scan.vibe_budget.is_none());
    }

    #[test]
    fn trpc_parser_finds_vibe_usage_record() {
        // tRPC v10 batch envelope.
        let body = serde_json::json!([
            { "result": { "data": { "usage_percentage": "42", "initial_budget": "100", "currency": "EUR", "windows": [] } } }
        ]);
        let record = parse_trpc_vibe_usage(&body).expect("vibe usage");
        assert_eq!(record["usage_percentage"], "42");
        assert!(parse_budget_info(&record).is_some());

        // Windows-carrying record found at any depth.
        let nested =
            serde_json::json!({ "outer": { "result": { "windows": [ { "name": "5h" } ] } } });
        assert!(parse_trpc_vibe_usage(&nested).is_some());

        // Unrelated payloads are rejected.
        assert!(
            parse_trpc_vibe_usage(&serde_json::json!([ { "error": { "message": "nope" } } ]))
                .is_none()
        );
    }

    // -- admin parsers ---------------------------------------------------------

    #[test]
    fn admin_parsers_extract_cap_rate_and_seats() {
        let cap = parse_spending_cap(&serde_json::json!({
            "limits": { "completion": { "usage_limit": "500", "total_usage": 120, "monthly_limit_reached": false, "no_monthly_limit": false } },
            "currency": "EUR",
            "last_payment_failure": true,
        }))
        .expect("cap");
        assert_eq!(cap.limit, Some(500.0));
        assert_eq!(cap.used, Some(120.0));
        assert_eq!(cap.reached, Some(false));
        assert_eq!(cap.no_limit, Some(false));
        assert_eq!(cap.currency.as_deref(), Some("EUR"));
        assert_eq!(cap.payment_failure, Some(true));
        assert!(parse_spending_cap(&serde_json::json!({})).is_none());

        let (rps, rate_json) = parse_rate_limit(&serde_json::json!({
            "requests_per_second": "600",
            "tokens_limits_by_model": { "mistral-large-latest": 100_000 },
        }));
        assert_eq!(rps, Some(600));
        let rate_json =
            serde_json::from_str::<Value>(&rate_json.expect("rate json")).expect("json");
        assert!(rate_json.get("tokens_limits_by_model").is_some());

        let seats = parse_seat_summary(&serde_json::json!({
            "data": [
                { "user": "a@b.c", "api_cap": "10" },
                { "user": null, "email": null },
                { "user": "d@e.f" },
            ],
        }))
        .expect("seats");
        let seats = serde_json::from_str::<Value>(&seats).expect("json");
        assert_eq!(seats["total_seats"], 3);
        assert_eq!(seats["unassigned_seats"], 1);

        // No recognizable seat array → no summary.
        assert!(parse_seat_summary(&serde_json::json!({ "unexpected": true })).is_none());
    }

    #[test]
    fn subscription_and_whoami_parsers_are_lenient() {
        let plan = parse_subscription(&serde_json::json!({
            "plan_name": "TEAM",
            "payg_enabled": "true",
            "vibe_payg_enabled": false,
        }));
        assert_eq!(plan.plan_name.as_deref(), Some("TEAM"));
        assert_eq!(plan.payg_enabled, true);
        assert_eq!(plan.vibe_payg_enabled, false);
        assert!(!plan.enterprise);

        let enterprise = parse_subscription(&serde_json::json!({ "plan": "Enterprise" }));
        assert!(enterprise.enterprise);

        let identity = parse_whoami(&serde_json::json!({
            "email": "dev@example.com",
            "organization": { "id": "org_1", "name": "Personal" },
            "workspace_name": "main",
        }));
        assert_eq!(identity.email.as_deref(), Some("dev@example.com"));
        assert_eq!(identity.org_id.as_deref(), Some("org_1"));
        assert_eq!(identity.org_name.as_deref(), Some("Personal"));
        assert_eq!(identity.workspace_name.as_deref(), Some("main"));

        // Empty bodies yield defaults, never panics.
        assert!(parse_subscription(&serde_json::json!({}))
            .plan_name
            .is_none());
        assert!(parse_whoami(&serde_json::Value::Null).email.is_none());
    }

    #[test]
    fn parse_whoami_reads_nested_gateway_shape() {
        // The live gateway nests identity under principal/organization/workspace.
        let identity = parse_whoami(&serde_json::json!({
            "principal": { "email": "dev@example.com", "first_name": "Dev" },
            "organization": { "id": "org_1", "name": "Personal" },
            "workspace": { "name": "Default Workspace" },
        }));
        assert_eq!(identity.email.as_deref(), Some("dev@example.com"));
        assert_eq!(identity.org_id.as_deref(), Some("org_1"));
        assert_eq!(identity.org_name.as_deref(), Some("Personal"));
        assert_eq!(
            identity.workspace_name.as_deref(),
            Some("Default Workspace")
        );
    }

    // -- error classification ---------------------------------------------------

    #[test]
    fn cookie_status_classification_maps_3xx_challenge_and_429() {
        assert!(classify_cookie_status(200, false).is_none());
        assert_eq!(
            classify_cookie_status(302, false),
            Some(LaneError::Unauthorized)
        );
        assert_eq!(
            classify_cookie_status(401, false),
            Some(LaneError::Unauthorized)
        );
        assert_eq!(
            classify_cookie_status(429, false),
            Some(LaneError::RateLimited)
        );
        assert_eq!(
            classify_cookie_status(200, true),
            Some(LaneError::Challenge)
        );
        assert_eq!(
            classify_cookie_status(503, false),
            Some(LaneError::Http { status: 503 })
        );
    }

    #[test]
    fn total_failure_classification_prefers_auth_then_rate_then_actionable() {
        // Every lane 401/403 → auth rejected.
        let auth = classify_total_failure(&[LaneError::Unauthorized, LaneError::Unauthorized]);
        assert_eq!(auth.kind, MergeErrorKind::AuthRejected);
        assert!(auth.message.contains("401"));

        // Any 429 → rate limited, even mixed with auth failures.
        let rate = classify_total_failure(&[LaneError::Unauthorized, LaneError::RateLimited]);
        assert_eq!(rate.kind, MergeErrorKind::RateLimited);
        assert!(rate.message.to_ascii_lowercase().contains("rate"));

        // Cloudflare challenge → unavailable.
        let challenge = classify_total_failure(&[LaneError::Challenge]);
        assert_eq!(challenge.kind, MergeErrorKind::Unavailable);

        // Otherwise the first actionable HTTP/network error.
        let http = classify_total_failure(&[LaneError::Http { status: 503 }, LaneError::Network]);
        assert_eq!(http.kind, MergeErrorKind::Other);
        assert!(http.message.contains("503"));

        // No errors recorded → empty-data message.
        assert_eq!(classify_total_failure(&[]).kind, MergeErrorKind::Other);
    }
}
