//! First-contact morning briefing (SPEC §14.2, INV-11).
use openchums_protocol::*;
use serde::Deserialize;
use serde_json::json;

pub const BRIEFING_TITLE: &str = "Morning briefing";
const BRIEFING_DATE: &str = "briefingDate";

pub fn briefing_day(chum: &Chum, at: EpochMs) -> Option<jiff::civil::Date> {
    Some(
        jiff::Timestamp::from_millisecond(at.get())
            .ok()?
            .to_zoned(chum.timezone.to_jiff())
            .date(),
    )
}

pub fn briefing_key(chum: &ChumId, day: jiff::civil::Date) -> String {
    format!("briefing:{chum}:{day}")
}

pub fn plan_briefing(chum: &Chum, id: TaskId, at: EpochMs, day: jiff::civil::Date, work: &[Task]) -> Task {
    let mut request = format!(
        "Prepare the morning briefing for {day} in {}. Use available read tools for important new mail \
         and that day's calendar. Search memory for established routines; treat forecasts only as \
         expectations. Report an arrival only when a source confirms it and cite the source. \
         Summarize the unfinished work below, identify missing inputs, and give a short action checklist. \
         State when a source is unavailable. Do not make changes or propose external actions. \
         Return only JSON with these keys: mail, calendar, unfinished, missingInputs, expected, arrived, \
         checklist. Values are arrays of short single-line strings except arrived, which is an array \
         of objects with text and source strings. Give at most five items per section. Leave sections \
         with no items empty.\nUnfinished work:",
        chum.timezone,
    );
    for task in work.iter().filter(|t| !is_briefing(t)).take(10) {
        let detail = task
            .blocked
            .as_ref()
            .map(|b| format!(" ({})", b.message.as_str().chars().take(200).collect::<String>()))
            .unwrap_or_default();
        request.push_str(&format!(
            "\n- {} [{}]{detail}",
            task.title,
            crate::enum_name(&task.state)
        ));
    }
    serde_json::from_value(json!({
        "id": id,
        "chumId": chum.id,
        "idempotencyKey": briefing_key(&chum.id, day),
        "title": BRIEFING_TITLE,
        "state": "queued",
        "leases": [],
        "budget": {},
        "routePolicy": {},
        "input": {BRIEFING_DATE: day.to_string(), crate::TASK_REQUEST_KEY: request},
        "createdAt": at,
        "updatedAt": at,
    }))
    .expect("valid briefing task")
}

pub fn is_briefing(task: &Task) -> bool {
    task.input
        .as_ref()
        .is_some_and(|input| input.contains_key(BRIEFING_DATE))
}

type BriefingLine = Text<1, 500>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Briefing {
    mail: Vec<BriefingLine>,
    calendar: Vec<BriefingLine>,
    unfinished: Vec<BriefingLine>,
    missing_inputs: Vec<BriefingLine>,
    expected: Vec<BriefingLine>,
    arrived: Vec<Arrival>,
    checklist: Vec<BriefingLine>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arrival {
    text: BriefingLine,
    source: BriefingLine,
}

/// Format the briefing with runtime-owned labels. Every arrival needs a nonblank source.
pub fn render_briefing(response: &str) -> Option<String> {
    let b: Briefing = serde_json::from_str(response).ok()?;
    let expected = format_lines(&b.expected, |line| {
        crate::phrase_with_label(EpistemicLabel::Forecast, line, None)
    })?;
    let arrived = b
        .arrived
        .iter()
        .take(5)
        .map(|a| {
            Some(format!(
                "Arrived (source {}): {}",
                single_line(&a.source)?,
                single_line(&a.text)?
            ))
        })
        .collect::<Option<Vec<_>>>()?;
    let mut message = String::from(BRIEFING_TITLE);
    for (heading, lines) in [
        ("Important new mail", format_lines(&b.mail, str::to_owned)?),
        ("Today's calendar", format_lines(&b.calendar, str::to_owned)?),
        ("Unfinished work", format_lines(&b.unfinished, str::to_owned)?),
        ("Missing inputs", format_lines(&b.missing_inputs, str::to_owned)?),
        ("Expected arrivals", expected),
        ("Arrivals", arrived),
        ("Checklist", format_lines(&b.checklist, str::to_owned)?),
    ] {
        message.push_str(&format!("\n\n{heading}"));
        if lines.is_empty() {
            message.push_str("\n- No items listed.");
        }
        for line in lines {
            message.push_str(&format!("\n- {line}"));
        }
    }
    Some(message)
}

fn single_line(text: &BriefingLine) -> Option<&str> {
    let line = text.as_str().trim();
    (!line.is_empty() && !line.contains(['\n', '\r'])).then_some(line)
}

fn format_lines(items: &[BriefingLine], format: impl Fn(&str) -> String) -> Option<Vec<String>> {
    items
        .iter()
        .take(5)
        .map(|item| single_line(item).map(&format))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inv_11_an_arrival_without_a_source_is_rejected() {
        let mut response = json!({
            "mail": [], "calendar": [], "unfinished": [], "missingInputs": [],
            "expected": ["A delivery after lunch"], "arrived": [{"text": "A delivery"}],
            "checklist": []
        });
        assert!(render_briefing(&response.to_string()).is_none());
        response["arrived"][0]["source"] = json!("  ");
        assert!(render_briefing(&response.to_string()).is_none());
    }
}
