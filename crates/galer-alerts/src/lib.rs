use galer_series::BarSeries;
use galer_types::{InstrumentId, Timeframe};
use serde::{Deserialize, Serialize};

/// Trigger condition for an alert rule.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AlertCondition {
    PriceAbove(f64),
    PriceBelow(f64),
    CrossesUp(f64),
    CrossesDown(f64),
}

/// Optional scheduling/deduplication rules for creating an alert rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlertOptions {
    pub fire_once: bool,
    pub cooldown_secs: Option<u64>,
    pub expires_at_ms: Option<i64>,
    pub once_per_bar_close: bool,
}

impl Default for AlertOptions {
    fn default() -> Self {
        Self {
            fire_once: true,
            cooldown_secs: None,
            expires_at_ms: None,
            once_per_bar_close: false,
        }
    }
}

/// Registered alert rule matching `/api/alert-rules` and `alerts:open`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AlertRule {
    pub id: String,
    pub title: String,
    pub instrument: InstrumentId,
    pub timeframe: Timeframe,
    pub condition: AlertCondition,
    pub active: bool,
    pub fire_once: bool,
    /// Bar timestamp (`bar.time_ms`) when this rule last fired (prevents duplicate firing within the same bar).
    #[serde(default)]
    pub last_triggered_bar_ms: Option<i64>,
    /// Tracks whether the threshold condition was already satisfied on the previous evaluation
    /// so `PriceAbove`/`PriceBelow` trigger only on edge crossing rather than spamming on every tick.
    #[serde(default)]
    pub condition_met: bool,
    /// Minimum cooldown duration in seconds between consecutive triggers for recurring alerts.
    #[serde(default)]
    pub cooldown_secs: Option<u64>,
    /// Optional UTC epoch timestamp (ms) after which the rule expires and auto-deactivates.
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
    /// When `true`, evaluates strictly on bar close (ignoring intrabar forming ticks).
    #[serde(default)]
    pub once_per_bar_close: bool,
    /// Timestamp (ms) of the last fired event for [`Self::cooldown_secs`] enforcement.
    #[serde(default)]
    pub last_triggered_at_ms: Option<i64>,
    /// Most recent bar timestamp observed for detecting bar-close rollovers.
    #[serde(default)]
    pub last_seen_bar_ms: Option<i64>,
}

impl AlertRule {
    /// Clears edge/bar deduplication state (e.g. when a user manually re-arms a paused rule).
    pub fn reset_trigger_state(&mut self) {
        self.last_triggered_bar_ms = None;
        self.condition_met = false;
        self.last_triggered_at_ms = None;
        self.last_seen_bar_ms = None;
    }
}

/// Triggered alert notification record matching `/api/alert-events`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AlertEvent {
    pub event_id: String,
    pub rule_id: String,
    pub title: String,
    pub instrument: InstrumentId,
    pub timeframe: Timeframe,
    pub trigger_price: f64,
    pub bar_time_ms: i64,
    pub message: String,
}

/// Deterministic alert engine.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AlertStore {
    pub rules: Vec<AlertRule>,
    pub events: Vec<AlertEvent>,
    next_rule: u64,
    next_event: u64,
}

impl AlertStore {
    pub fn add_rule(
        &mut self,
        title: impl Into<String>,
        instrument: InstrumentId,
        timeframe: Timeframe,
        condition: AlertCondition,
        fire_once: bool,
    ) -> AlertRule {
        self.add_rule_with_options(
            title,
            instrument,
            timeframe,
            condition,
            AlertOptions {
                fire_once,
                ..AlertOptions::default()
            },
        )
    }

    pub fn add_rule_with_options(
        &mut self,
        title: impl Into<String>,
        instrument: InstrumentId,
        timeframe: Timeframe,
        condition: AlertCondition,
        options: AlertOptions,
    ) -> AlertRule {
        self.next_rule = self.next_rule.saturating_add(1);
        let rule = AlertRule {
            id: format!("alr-{:05}", self.next_rule),
            title: title.into(),
            instrument,
            timeframe,
            condition,
            active: true,
            fire_once: options.fire_once,
            last_triggered_bar_ms: None,
            condition_met: false,
            cooldown_secs: options.cooldown_secs,
            expires_at_ms: options.expires_at_ms,
            once_per_bar_close: options.once_per_bar_close,
            last_triggered_at_ms: None,
            last_seen_bar_ms: None,
        };
        self.rules.push(rule.clone());
        rule
    }

    pub fn remove_rule(&mut self, rule_id: &str) -> bool {
        let before = self.rules.len();
        self.rules.retain(|r| r.id != rule_id);
        self.rules.len() != before
    }

    /// Toggles `active` on the matching rule. Re-activating a paused rule clears its prior
    /// per-bar / edge deduplication state so it can fire cleanly on the next valid crossing.
    pub fn toggle_rule(&mut self, rule_id: &str) -> Option<bool> {
        let rule = self.rules.iter_mut().find(|r| r.id == rule_id)?;
        rule.active = !rule.active;
        if rule.active {
            rule.reset_trigger_state();
        }
        Some(rule.active)
    }

    /// Evaluates active rules for `series.instrument` against the latest two bars with strict
    /// edge-crossing and per-bar (`curr.time_ms`) deduplication so repeated WebSocket trade ticks
    /// above/below a threshold never spam alerts.
    pub fn evaluate_series(&mut self, series: &BarSeries) -> Vec<AlertEvent> {
        let eval_time_ms = series.last().map_or(0, |b| b.time_ms);
        self.evaluate_series_with_options(series, false, eval_time_ms)
    }

    /// Evaluates active rules with explicit `is_bar_close` and `eval_time_ms` context so
    /// `once_per_bar_close`, `cooldown_secs`, and `expires_at_ms` are enforced accurately.
    pub fn evaluate_series_with_options(
        &mut self,
        series: &BarSeries,
        is_bar_close: bool,
        eval_time_ms: i64,
    ) -> Vec<AlertEvent> {
        let Some(latest) = series.last() else {
            return Vec::new();
        };
        let prev_latest = if series.len() >= 2 {
            series.get(series.len().saturating_sub(2))
        } else {
            None
        };
        let prev_prev_latest = if series.len() >= 3 {
            series.get(series.len().saturating_sub(3))
        } else {
            None
        };
        let clock_ms = eval_time_ms.max(latest.time_ms);

        let mut fired = Vec::new();
        for rule in &mut self.rules {
            if !rule.active || rule.instrument != series.instrument {
                continue;
            }
            if let Some(exp_ms) = rule.expires_at_ms
                && clock_ms >= exp_ms
            {
                rule.active = false;
                continue;
            }

            let rolled_new_bar = rule
                .last_seen_bar_ms
                .is_some_and(|seen| latest.time_ms > seen);
            rule.last_seen_bar_ms = Some(latest.time_ms);

            let (curr, prev) = if rule.once_per_bar_close {
                if is_bar_close {
                    (latest, prev_latest)
                } else if rolled_new_bar {
                    let Some(closed_bar) = prev_latest else {
                        continue;
                    };
                    (closed_bar, prev_prev_latest)
                } else {
                    // Intrabar tick while rule is restricted to bar close -> skip.
                    continue;
                }
            } else {
                (latest, prev_latest)
            };

            let already_fired_this_bar = rule.last_triggered_bar_ms == Some(curr.time_ms);
            let in_cooldown = rule.cooldown_secs.is_some_and(|secs| {
                let cd_ms = i64::try_from(secs.saturating_mul(1_000)).unwrap_or(i64::MAX);
                rule.last_triggered_at_ms
                    .is_some_and(|last_at| clock_ms.saturating_sub(last_at) < cd_ms)
            });

            let hit = match rule.condition {
                AlertCondition::PriceAbove(lvl) => {
                    let met = curr.close > lvl;
                    let crossed_into_zone =
                        !rule.condition_met || prev.is_some_and(|p| p.close <= lvl);
                    rule.condition_met = met;
                    met && crossed_into_zone && !already_fired_this_bar && !in_cooldown
                }
                AlertCondition::PriceBelow(lvl) => {
                    let met = curr.close < lvl;
                    let crossed_into_zone =
                        !rule.condition_met || prev.is_some_and(|p| p.close >= lvl);
                    rule.condition_met = met;
                    met && crossed_into_zone && !already_fired_this_bar && !in_cooldown
                }
                AlertCondition::CrossesUp(lvl) => {
                    let crossed = prev.is_some_and(|p| p.close <= lvl) && curr.close > lvl;
                    rule.condition_met = curr.close > lvl;
                    crossed && !already_fired_this_bar && !in_cooldown
                }
                AlertCondition::CrossesDown(lvl) => {
                    let crossed = prev.is_some_and(|p| p.close >= lvl) && curr.close < lvl;
                    rule.condition_met = curr.close < lvl;
                    crossed && !already_fired_this_bar && !in_cooldown
                }
            };
            if hit {
                rule.last_triggered_bar_ms = Some(curr.time_ms);
                rule.last_triggered_at_ms = Some(clock_ms);
                self.next_event = self.next_event.saturating_add(1);
                let ev = AlertEvent {
                    event_id: format!("aev-{:05}", self.next_event),
                    rule_id: rule.id.clone(),
                    title: rule.title.clone(),
                    instrument: rule.instrument.clone(),
                    timeframe: rule.timeframe,
                    trigger_price: curr.close,
                    bar_time_ms: curr.time_ms,
                    message: format!(
                        "{} triggered at {:.2} ({})",
                        rule.title,
                        curr.close,
                        rule.instrument.as_str()
                    ),
                };
                self.events.push(ev.clone());
                fired.push(ev);
                if rule.fire_once {
                    rule.active = false;
                }
            }
        }
        fired
    }
}

fn escape_xml_and_ps_single(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("''"),
            '\r' | '\n' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Builds a safe PowerShell WinRT Toast notification script with XML + PowerShell escaping.
pub fn build_windows_toast_script(title: &str, body: &str) -> String {
    let safe_title = escape_xml_and_ps_single(title);
    let safe_body = escape_xml_and_ps_single(body);
    format!(
        "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
[Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null; \
$xml = New-Object Windows.Data.Xml.Dom.XmlDocument; \
$xml.LoadXml('<toast><visual><binding template=\"ToastText02\"><text id=\"1\">{safe_title}</text><text id=\"2\">{safe_body}</text></binding></visual></toast>'); \
$toast = New-Object Windows.UI.Notifications.ToastNotification $xml; \
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('GALER').Show($toast)"
    )
}

fn escape_applescript_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\r' | '\n' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Builds a safe macOS AppleScript `display notification` snippet with backslash/quote escaping.
pub fn build_macos_notification_script(title: &str, body: &str) -> String {
    let safe_title = escape_applescript_string(title);
    let safe_body = escape_applescript_string(body);
    format!(
        "display notification \"{safe_body}\" with title \"GALER\" subtitle \"{safe_title}\""
    )
}

/// Fires a non-blocking OS Toast notification on Windows (using `CREATE_NO_WINDOW` so zero console
/// window ever flashes) or native notification banner on macOS (`osascript`).
/// Set `GALER_DISABLE_TOASTS=1` to suppress in headless/automated runs.
pub fn notify_alert_toast_nonblocking(title: &str, body: &str) {
    if std::env::var("GALER_DISABLE_TOASTS").is_ok() {
        return;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let script = build_windows_toast_script(title, body);
        let _ = std::thread::Builder::new()
            .name("galer-toast".to_owned())
            .spawn(move || {
                let _ = std::process::Command::new("powershell.exe")
                    .args([
                        "-NoProfile",
                        "-NonInteractive",
                        "-WindowStyle",
                        "Hidden",
                        "-Command",
                        &script,
                    ])
                    .creation_flags(CREATE_NO_WINDOW)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status();
            });
    }
    #[cfg(target_os = "macos")]
    {
        let script = build_macos_notification_script(title, body);
        let _ = std::thread::Builder::new()
            .name("galer-toast".to_owned())
            .spawn(move || {
                let _ = std::process::Command::new("osascript")
                    .args(["-e", &script])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status();
            });
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (title, body);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use galer_types::Bar;

    #[test]
    fn alert_crosses_up_fires_once() {
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let mut store = AlertStore::default();
        store.add_rule(
            "Break 95k",
            inst.clone(),
            Timeframe::M15,
            AlertCondition::CrossesUp(95_000.0),
            true,
        );
        let mut s = BarSeries::new(inst, Timeframe::M15);
        s.push(Bar::new(1_000, 94_800.0, 94_950.0, 94_700.0, 94_900.0, 10.0).unwrap())
            .unwrap();
        assert!(store.evaluate_series(&s).is_empty());
        s.push(Bar::new(2_000, 94_900.0, 95_200.0, 94_850.0, 95_100.0, 15.0).unwrap())
            .unwrap();
        let fired = store.evaluate_series(&s);
        assert_eq!(fired.len(), 1);
        assert!(store.evaluate_series(&s).is_empty());
    }

    #[test]
    fn price_above_has_zero_tick_spam_on_repeated_ticks_and_rearms_after_pullback() {
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let mut store = AlertStore::default();
        store.add_rule(
            "BTC > 95k",
            inst.clone(),
            Timeframe::M15,
            AlertCondition::PriceAbove(95_000.0),
            false,
        );

        let mut s = BarSeries::new(inst, Timeframe::M15);
        s.push(Bar::new(1_000, 94_800.0, 94_950.0, 94_700.0, 94_900.0, 10.0).unwrap())
            .unwrap();
        assert!(store.evaluate_series(&s).is_empty());

        // 20 rapid WS trade ticks inside the SAME bar (t=2_000) all above 95_000 -> must fire ONCE.
        let mut total_fired = 0_usize;
        for tick in 0..20_u32 {
            let close = 95_050.0 + f64::from(tick) * 5.0;
            s.push(Bar::new(2_000, 94_900.0, close + 10.0, 94_880.0, close, 20.0 + f64::from(tick)).unwrap())
                .unwrap();
            total_fired += store.evaluate_series(&s).len();
        }
        assert_eq!(total_fired, 1, "repeated WS ticks above threshold must fire at most once");

        // Intra-bar dip below threshold and bounce back above within the SAME bar (t=2_000) -> still deduped!
        s.push(Bar::new(2_000, 94_900.0, 95_200.0, 94_850.0, 94_950.0, 45.0).unwrap())
            .unwrap();
        assert!(store.evaluate_series(&s).is_empty());
        s.push(Bar::new(2_000, 94_900.0, 95_250.0, 94_850.0, 95_220.0, 46.0).unwrap())
            .unwrap();
        assert!(store.evaluate_series(&s).is_empty(), "same bar must not re-fire on intra-bar whipsaw");

        // Next bar (t=3_000) remaining above threshold without dipping -> zero spam!
        s.push(Bar::new(3_000, 95_220.0, 95_400.0, 95_100.0, 95_300.0, 12.0).unwrap())
            .unwrap();
        assert!(store.evaluate_series(&s).is_empty(), "staying above threshold across bars must not spam");

        // Pullback bar (t=4_000) closes below 95_000 -> re-arms condition state.
        s.push(Bar::new(4_000, 95_300.0, 95_310.0, 94_800.0, 94_850.0, 14.0).unwrap())
            .unwrap();
        assert!(store.evaluate_series(&s).is_empty());

        // Fresh breakout bar (t=5_000) crosses back above 95_000 -> fires once cleanly!
        s.push(Bar::new(5_000, 94_850.0, 95_180.0, 94_820.0, 95_120.0, 18.0).unwrap())
            .unwrap();
        assert_eq!(store.evaluate_series(&s).len(), 1);
        assert!(store.evaluate_series(&s).is_empty());
    }

    #[test]
    fn price_below_fire_once_disarms_and_crosses_up_non_fire_once_dedupes_per_bar() {
        let inst = InstrumentId::new("BINANCE:ETHUSDT").unwrap();
        let mut store = AlertStore::default();
        store.add_rule(
            "ETH < 3000 once",
            inst.clone(),
            Timeframe::M5,
            AlertCondition::PriceBelow(3_000.0),
            true,
        );
        store.add_rule(
            "ETH crosses 3100 recurring",
            inst.clone(),
            Timeframe::M5,
            AlertCondition::CrossesUp(3_100.0),
            false,
        );

        let mut s = BarSeries::new(inst, Timeframe::M5);
        s.push(Bar::new(1_000, 3_050.0, 3_060.0, 3_040.0, 3_050.0, 10.0).unwrap())
            .unwrap();
        assert!(store.evaluate_series(&s).is_empty());

        // Drops below 3000 -> fire_once rule fires once and deactivates permanently.
        s.push(Bar::new(2_000, 3_050.0, 3_055.0, 2_980.0, 2_990.0, 12.0).unwrap())
            .unwrap();
        let fired = store.evaluate_series(&s);
        assert_eq!(fired.len(), 1);
        assert!(!store.rules.first().unwrap().active);

        // Bounce above 3000 then dip back below -> fire_once rule remains inactive.
        s.push(Bar::new(3_000, 2_990.0, 3_030.0, 2_985.0, 3_020.0, 11.0).unwrap())
            .unwrap();
        assert!(store.evaluate_series(&s).is_empty());
        s.push(Bar::new(4_000, 3_020.0, 3_025.0, 2_950.0, 2_960.0, 15.0).unwrap())
            .unwrap();
        assert!(store.evaluate_series(&s).is_empty());

        // Crosses up 3100 on bar t=5_000 with 10 ticks -> recurring CrossesUp fires ONCE for that bar.
        let mut cross_fires = 0_usize;
        for tick in 0..10_u32 {
            let px = 3_110.0 + f64::from(tick) * 2.0;
            s.push(Bar::new(5_000, 2_960.0, px + 5.0, 2_960.0, px, 20.0 + f64::from(tick)).unwrap())
                .unwrap();
            cross_fires += store.evaluate_series(&s).len();
        }
        assert_eq!(cross_fires, 1);
    }

    #[test]
    fn cooldown_expiry_and_once_per_bar_close_are_enforced() {
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let mut store = AlertStore::default();
        store.add_rule_with_options(
            "Cooldown 60s",
            inst.clone(),
            Timeframe::M1,
            AlertCondition::PriceAbove(100.0),
            AlertOptions {
                fire_once: false,
                cooldown_secs: Some(60),
                expires_at_ms: Some(200_000),
                once_per_bar_close: false,
            },
        );
        store.add_rule_with_options(
            "Close only",
            inst.clone(),
            Timeframe::M1,
            AlertCondition::PriceAbove(100.0),
            AlertOptions {
                fire_once: false,
                cooldown_secs: None,
                expires_at_ms: None,
                once_per_bar_close: true,
            },
        );

        let mut s = BarSeries::new(inst, Timeframe::M1);
        s.push(Bar::new(10_000, 98.0, 99.0, 97.0, 99.0, 10.0).unwrap()).unwrap();
        assert!(store.evaluate_series_with_options(&s, false, 10_000).is_empty());

        // Intrabar breakout at t=20_000: Cooldown rule fires; Close-only rule MUST NOT fire intrabar!
        s.push(Bar::new(20_000, 99.0, 102.0, 98.5, 101.0, 10.0).unwrap()).unwrap();
        let f1 = store.evaluate_series_with_options(&s, false, 20_000);
        assert_eq!(f1.len(), 1);
        assert_eq!(f1.first().unwrap().title, "Cooldown 60s");

        // Bar closes at t=20_000 -> Close-only rule fires now!
        let f_close = store.evaluate_series_with_options(&s, true, 25_000);
        assert_eq!(f_close.len(), 1);
        assert_eq!(f_close.first().unwrap().title, "Close only");

        // Pull back below 100 at t=30_000, then break above again at t=40_000 (within 60s cooldown!) -> blocked
        s.push(Bar::new(30_000, 101.0, 101.0, 98.0, 99.0, 10.0).unwrap()).unwrap();
        let _ = store.evaluate_series_with_options(&s, true, 30_000);
        s.push(Bar::new(40_000, 99.0, 102.0, 98.5, 101.5, 10.0).unwrap()).unwrap();
        let f_cd = store.evaluate_series_with_options(&s, false, 40_000);
        assert!(f_cd.is_empty(), "must respect 60s cooldown");

        // Pull back at t=80_000, break above at t=100_000 (80s elapsed >= 60s cooldown) -> fires!
        s.push(Bar::new(80_000, 101.5, 101.5, 98.0, 99.0, 10.0).unwrap()).unwrap();
        let _ = store.evaluate_series_with_options(&s, false, 80_000);
        s.push(Bar::new(100_000, 99.0, 103.0, 99.0, 102.0, 10.0).unwrap()).unwrap();
        let f_after_cd = store.evaluate_series_with_options(&s, false, 100_000);
        assert_eq!(f_after_cd.len(), 1);
        assert_eq!(f_after_cd.first().unwrap().title, "Cooldown 60s");

        // Past expires_at_ms (200_000) -> Cooldown rule expires and auto-deactivates,
        // while Close-only rule (no expiry) fires on rollover for the just-closed bar at t=100_000.
        s.push(Bar::new(205_000, 99.0, 105.0, 99.0, 104.0, 10.0).unwrap()).unwrap();
        let f_exp = store.evaluate_series_with_options(&s, false, 205_000);
        assert!(
            !f_exp.iter().any(|e| e.title == "Cooldown 60s"),
            "expired rule must not fire past expires_at_ms"
        );
        assert_eq!(f_exp.len(), 1);
        assert_eq!(f_exp.first().unwrap().title, "Close only");
        assert_eq!(f_exp.first().unwrap().bar_time_ms, 100_000);
        assert!(!store.rules.first().unwrap().active);

        // Verify Toast XML escaping and macOS AppleScript escaping
        let script = build_windows_toast_script("BTC <100k> & 'Alert'", "Price > \"95k\"");
        assert!(script.contains("&lt;100k&gt; &amp; ''Alert''"));
        assert!(script.contains("&gt; &quot;95k&quot;"));

        let mac_script =
            build_macos_notification_script("BTC \"Breakout\"\nNow", r#"Crossed $100k \ live"#);
        assert!(mac_script.contains("display notification"));
        assert!(mac_script.contains(r#"with title "GALER""#));
        assert!(mac_script.contains(r#"subtitle "BTC \"Breakout\" Now""#));
        assert!(mac_script.contains(r#"Crossed $100k \\ live"#));
        assert!(!mac_script.contains('\n'));
    }
}
