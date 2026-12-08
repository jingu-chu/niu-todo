use std::{collections::HashSet, path::Path};

use chrono::{DateTime, Datelike, Days, Local, NaiveDateTime, NaiveTime, TimeZone, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

const ALERTS: [(&str, &str, i64, &str); 3] = [
    ("warnedDue", "due", 15, "即将截止"),
    ("warnedRemind", "remind", 15, "提醒时间临近"),
    ("fired", "remind", 0, "待办提醒"),
];

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    frequency: Frequency,
    day: u8,
    time: NaiveTime,
    saved_at: i64,
    last_slot: i64,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Frequency {
    Off,
    Daily,
    Weekly,
}

#[derive(Deserialize)]
pub struct PlanInput {
    frequency: Frequency,
    day: u8,
    time: String,
}

fn timestamp(value: &str) -> Option<i64> {
    NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M")
        .ok()?
        .and_local_timezone(Local)
        .earliest()
        .map(|date| date.timestamp_millis())
}

fn bounded(value: &Value, max: usize) -> bool {
    value
        .as_str()
        .is_some_and(|text| text.encode_utf16().count() <= max)
}

pub fn external_url(value: &str) -> bool {
    value.encode_utf16().count() <= 2048
        && tauri::Url::parse(value).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
                && value
                    .get(url.scheme().len()..)
                    .is_some_and(|rest| rest.starts_with("://"))
        })
}

pub fn validate(mut data: Value) -> Result<Value> {
    if data["version"] != 1 {
        return Err("无法识别备份格式。".into());
    }
    if data.get("notes").is_none() {
        data["notes"] = json!([]);
    }
    for kind in ["tasks", "links", "notes"] {
        let items = data[kind].as_array().ok_or("无法识别备份格式。")?;
        let mut ids = HashSet::new();
        for item in items {
            let id = item["id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or("数据缺少编号。")?;
            if !bounded(&item["id"], 128)
                || !ids.insert(id)
                || !bounded(&item["name"], 100)
                || item["name"].as_str().unwrap_or_default().trim().is_empty()
            {
                return Err("备份含有无效或重复的数据。".into());
            }
            match kind {
                "tasks" => validate_task(item)?,
                "links" => {
                    if !item["url"]
                        .as_str()
                        .is_some_and(|url| url.is_empty() || external_url(url))
                        || !item.get("logo").is_none_or(|logo| {
                            bounded(logo, 32000)
                                && logo.as_str().is_some_and(|text| {
                                    text.is_empty()
                                        || text.strip_prefix("data:image/webp;base64,").is_some_and(
                                            |body| {
                                                let chars = body.trim_end_matches('=');
                                                !chars.is_empty()
                                                    && body.len() - chars.len() <= 2
                                                    && chars.bytes().all(|byte| {
                                                        byte.is_ascii_alphanumeric()
                                                            || matches!(byte, b'+' | b'/')
                                                    })
                                            },
                                        )
                                })
                        })
                    {
                        return Err("备份中有无效的应用入口。".into());
                    }
                }
                _ => {
                    if !bounded(&item["body"], 4000)
                        || !item.get("bodyHtml").is_none_or(|html| bounded(html, 48000))
                        || !item["modifiedAt"]
                            .as_u64()
                            .is_some_and(|at| at <= 9_007_199_254_740_991)
                    {
                        return Err("备份中有无效的笔记。".into());
                    }
                }
            }
        }
    }
    if serde_json::to_vec(&data)?.len() > 6 * 1024 * 1024 {
        return Err("工作台数据超过 6 MB。".into());
    }
    Ok(data)
}

fn validate_task(task: &Value) -> Result<()> {
    let valid_time = |key| {
        task[key].as_str().is_some_and(|value: &str| {
            value.is_empty() || (value.len() == 16 && timestamp(value).is_some())
        })
    };
    if !valid_time("due")
        || !valid_time("remind")
        || !task["done"].is_boolean()
        || !task
            .get("details")
            .is_none_or(|value| value.is_null() || bounded(value, 4000))
        || !task
            .get("detailsHtml")
            .is_none_or(|value| value.is_null() || bounded(value, 48000))
        || !task.get("priority").is_none_or(|value| {
            value.is_null() || matches!(value.as_str(), Some("normal" | "high" | "urgent"))
        })
        || ALERTS
            .iter()
            .any(|&(stamp, time, _, _)| !task[stamp].is_null() && task[stamp] != task[time])
    {
        return Err("备份中有无效的待办。".into());
    }
    let nonblank = |value: &Value, limit| {
        bounded(value, limit) && value.as_str().is_some_and(|text| !text.trim().is_empty())
    };
    if !task.get("noteId").is_none_or(|value| nonblank(value, 128))
        || !task
            .get("noteExcerpt")
            .is_none_or(|value| !task["noteId"].is_null() && nonblank(value, 4000))
    {
        return Err("备份中有无效的笔记关联。".into());
    }
    Ok(())
}

fn default_data() -> Value {
    json!({ "version": 1, "tasks": [], "notes": [], "links": [] })
}

pub struct Store {
    db: Connection,
    pub backup_failed: bool,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch("
            PRAGMA journal_mode = WAL;
            CREATE TABLE IF NOT EXISTS state (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS backups (
                id INTEGER PRIMARY KEY, at INTEGER NOT NULL, automatic INTEGER NOT NULL, value TEXT NOT NULL
            );
        ")?;
        Ok(Self {
            db,
            backup_failed: false,
        })
    }

    fn read(&self, key: &str, default: impl FnOnce() -> Value) -> Result<Value> {
        let saved: Option<String> = self
            .db
            .query_row("SELECT value FROM state WHERE key = ?", [key], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(match saved {
            Some(text) => serde_json::from_str(&text)?,
            None => default(),
        })
    }

    fn write(db: &Connection, key: &str, value: &Value) -> Result<()> {
        db.execute("INSERT INTO state (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, serde_json::to_string(value)?])?;
        Ok(())
    }

    pub fn data(&self) -> Result<Value> {
        self.read("workbench", default_data)
    }

    pub fn save(&self, incoming: Value, restore: bool) -> Result<()> {
        let mut data = validate(incoming)?;
        if !restore {
            let previous = self.data()?;
            let by_id: std::collections::HashMap<_, _> = previous["tasks"]
                .as_array()
                .ok_or("无法读取工作台数据。")?
                .iter()
                .filter_map(|task| Some((task["id"].as_str()?, task)))
                .collect();
            for task in data["tasks"].as_array_mut().expect("validated tasks") {
                let saved = by_id.get(task["id"].as_str().unwrap_or_default());
                for (stamp, time, _, _) in ALERTS {
                    task[stamp] = saved
                        .filter(|saved| saved[time] == task[time])
                        .map_or(Value::Null, |saved| saved[stamp].clone());
                }
            }
        }
        Self::write(&self.db, "workbench", &data)
    }

    fn plan(&self) -> Result<Plan> {
        let mut value = self.read("plan", || {
            json!({
                "frequency": "off", "day": 1, "time": "18:00", "savedAt": 0, "lastSlot": 0
            })
        })?;
        if let Some(time) = value["time"].as_str().filter(|time| time.len() == 5) {
            value["time"] = json!(format!("{time}:00"));
        }
        Ok(serde_json::from_value(value)?)
    }

    fn plan_value(plan: &Plan) -> Result<Value> {
        let mut value = serde_json::to_value(plan)?;
        value["time"] = json!(plan.time.format("%H:%M").to_string());
        Ok(value)
    }

    pub fn set_plan(&mut self, input: PlanInput) -> Result<()> {
        let time = NaiveTime::parse_from_str(&input.time, "%H:%M")
            .ok()
            .filter(|_| input.day <= 6 && input.time.len() == 5)
            .ok_or("请选择有效的备份频率和时间。")?;
        let current = self.plan()?;
        if (input.frequency, input.day, time) != (current.frequency, current.day, current.time) {
            let plan = Plan {
                frequency: input.frequency,
                day: input.day,
                time,
                saved_at: Utc::now().timestamp_millis(),
                last_slot: 0,
            };
            Self::write(&self.db, "plan", &Self::plan_value(&plan)?)?;
        }
        self.backup_failed = false;
        Ok(())
    }

    pub fn backups(&self) -> Result<Value> {
        let mut query = self
            .db
            .prepare("SELECT at, automatic, value FROM backups ORDER BY id DESC LIMIT 5")?;
        let mut rows = query.query([])?;
        let mut history = Vec::new();
        while let Some(row) = rows.next()? {
            let text: String = row.get(2)?;
            history.push(json!({
                "at": row.get::<_, i64>(0)?, "auto": row.get::<_, bool>(1)?,
                "data": serde_json::from_str::<Value>(&text)?
            }));
        }
        Ok(
            json!({ "plan": Self::plan_value(&self.plan()?)?, "history": history, "failed": self.backup_failed }),
        )
    }

    pub fn backup(&mut self, automatic: Option<Plan>) -> Result<()> {
        let data = serde_json::to_string(&self.data()?)?;
        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT INTO backups (at, automatic, value) VALUES (?, ?, ?)",
            params![Utc::now().timestamp_millis(), automatic.is_some(), data],
        )?;
        tx.execute(
            "DELETE FROM backups WHERE id NOT IN (SELECT id FROM backups ORDER BY id DESC LIMIT 5)",
            [],
        )?;
        if let Some(plan) = automatic {
            Self::write(&tx, "plan", &Self::plan_value(&plan)?)?;
        }
        tx.commit()?;
        self.backup_failed = false;
        Ok(())
    }

    pub fn check_backup(&mut self, now: DateTime<Local>) -> Result<bool> {
        let mut plan = self.plan()?;
        if plan.frequency == Frequency::Off {
            return Ok(false);
        }
        let weekly = plan.frequency == Frequency::Weekly;
        let today = now.date_naive();
        let elapsed = (today.weekday().num_days_from_sunday() + 7 - u32::from(plan.day)) % 7;
        let mut day = today - Days::new(if weekly { elapsed.into() } else { 0 });
        if day.and_time(plan.time) > now.naive_local() {
            day = day - Days::new(if weekly { 7 } else { 1 });
        }
        let Some(slot) = Local
            .from_local_datetime(&day.and_time(plan.time))
            .earliest()
            .map(|slot| slot.timestamp_millis())
        else {
            return Ok(false);
        };
        if slot <= plan.saved_at || slot <= plan.last_slot {
            return Ok(false);
        }
        plan.last_slot = slot;
        self.backup(Some(plan))?;
        Ok(true)
    }

    pub fn pending_alerts(&self, now: i64) -> Result<(Value, Vec<String>)> {
        let mut data = self.data()?;
        let mut titles = Vec::new();
        let tasks = data["tasks"].as_array_mut().ok_or("无法读取工作台数据。")?;
        for task in tasks.iter_mut().filter(|task| task["done"] == false) {
            let mut notices = Vec::new();
            for (stamp, time, lead, label) in ALERTS {
                let Some(value) = task[time].as_str() else {
                    continue;
                };
                let Some(target) = timestamp(value) else {
                    continue;
                };
                if task[stamp] == task[time]
                    || now < target - lead * 60_000
                    || (lead > 0 && now >= target)
                {
                    continue;
                }
                notices.push(if lead == 0 {
                    label.into()
                } else {
                    format!("{label} {}", &value[11..])
                });
                task[stamp] = task[time].clone();
            }
            if !notices.is_empty() {
                titles.push(format!(
                    "{} · {}",
                    task["name"].as_str().unwrap_or_default(),
                    notices.join("、")
                ));
            }
            if titles.len() == 8 {
                break;
            }
        }
        Ok((data, titles))
    }

    pub fn record_alerts(&self, snapshot: &Value) -> Result<()> {
        let mut data = self.data()?;
        let shown: std::collections::HashMap<_, _> = snapshot["tasks"]
            .as_array()
            .ok_or("无法读取提醒数据。")?
            .iter()
            .filter_map(|task| Some((task["id"].as_str()?, task)))
            .collect();
        for task in data["tasks"]
            .as_array_mut()
            .ok_or("无法读取工作台数据。")?
            .iter_mut()
            .filter(|task| task["done"] == false)
        {
            let Some(record) = shown.get(task["id"].as_str().unwrap_or_default()) else {
                continue;
            };
            for (stamp, time, _, _) in ALERTS {
                if !record[stamp].is_null() && record[stamp] == task[time] {
                    task[stamp] = record[stamp].clone();
                }
            }
        }
        Self::write(&self.db, "workbench", &data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> Value {
        json!({
            "version": 1,
            "tasks": [{
                "id": "task", "name": "选区待办", "due": "2026-12-07T13:00",
                "remind": "2026-12-07T13:00", "done": false, "fired": null,
                "noteId": "note", "noteExcerpt": "选中的内容"
            }],
            "notes": [{
                "id": "note", "name": "笔记", "body": "选中的内容",
                "bodyHtml": "<table><tbody><tr><td>选中的内容</td></tr></tbody></table>",
                "modifiedAt": 0
            }],
            "links": [{ "id": "link", "name": "应用", "url": "https://example.com/" }]
        })
    }

    #[test]
    fn reminder_stamps_survive_edits_but_reset_after_rescheduling() -> Result<()> {
        let store = Store::open(Path::new(":memory:"))?;
        let incoming = snapshot();
        let target = timestamp("2026-12-07T13:00").unwrap();
        store.save(incoming.clone(), true)?;
        assert!(store.pending_alerts(target - 16 * 60_000)?.1.is_empty());
        let (marked, titles) = store.pending_alerts(target - 15 * 60_000)?;
        assert!(titles[0].contains("即将截止"));
        assert!(titles[0].contains("提醒时间临近"));
        store.record_alerts(&marked)?;
        store.save(incoming.clone(), false)?;
        assert!(store.pending_alerts(target - 14 * 60_000)?.1.is_empty());
        let (marked, titles) = store.pending_alerts(target)?;
        assert!(titles[0].contains("待办提醒"));
        store.record_alerts(&marked)?;
        let mut rescheduled = incoming;
        rescheduled["tasks"][0]["remind"] = json!("2026-12-07T13:01");
        store.save(rescheduled, false)?;
        assert!(store.pending_alerts(target)?.1[0].contains("提醒时间临近"));
        Ok(())
    }

    #[test]
    fn existing_json_can_be_restored_and_scheduled_backup_runs_once() -> Result<()> {
        let mut store = Store::open(Path::new(":memory:"))?;
        store.save(snapshot(), true)?;
        for _ in 0..6 {
            store.backup(None)?;
        }
        assert_eq!(store.backups()?["history"].as_array().unwrap().len(), 5);
        store.set_plan(PlanInput {
            frequency: Frequency::Daily,
            day: 1,
            time: "18:00".into(),
        })?;
        let tomorrow = Local::now() + chrono::Duration::days(2);
        assert!(store.check_backup(tomorrow)?);
        assert!(!store.check_backup(tomorrow)?);
        let backup = store.backups()?;
        let restored = backup["history"][0]["data"].clone();
        store.save(default_data(), true)?;
        store.save(restored, true)?;
        assert_eq!(store.data()?["notes"], snapshot()["notes"]);
        let mut unsafe_backup = snapshot();
        unsafe_backup["links"][0]["url"] = json!("file:///C:/Windows");
        assert!(store.save(unsafe_backup, true).is_err());
        Ok(())
    }
}
