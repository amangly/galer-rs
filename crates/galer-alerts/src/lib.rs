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
        self.next_rule = self.next_rule.saturating_add(1);
        let rule = AlertRule {
            id: format!("alr-{:05}", self.next_rule),
            title: title.into(),
            instrument,
            timeframe,
            condition,
            active: true,
            fire_once,
        };
        self.rules.push(rule.clone());
        rule
    }

    pub fn remove_rule(&mut self, rule_id: &str) -> bool {
        let before = self.rules.len();
        self.rules.retain(|r| r.id != rule_id);
        self.rules.len() != before
    }

    /// Evaluates active rules for `series.instrument` against the latest two bars.
    pub fn evaluate_series(&mut self, series: &BarSeries) -> Vec<AlertEvent> {
        let Some(curr) = series.last() else {
            return Vec::new();
        };
        let prev = if series.len() >= 2 {
            series.get(series.len().saturating_sub(2))
        } else {
            None
        };

        let mut fired = Vec::new();
        for rule in &mut self.rules {
            if !rule.active || rule.instrument != series.instrument {
                continue;
            }
            let hit = match rule.condition {
                AlertCondition::PriceAbove(lvl) => curr.close > lvl,
                AlertCondition::PriceBelow(lvl) => curr.close < lvl,
                AlertCondition::CrossesUp(lvl) => {
                    prev.is_some_and(|p| p.close <= lvl) && curr.close > lvl
                }
                AlertCondition::CrossesDown(lvl) => {
                    prev.is_some_and(|p| p.close >= lvl) && curr.close < lvl
                }
            };
            if hit {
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
}
