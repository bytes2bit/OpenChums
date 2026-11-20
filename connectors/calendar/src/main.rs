#![forbid(unsafe_code)]

use jiff::{Timestamp, civil::Date, tz::TimeZone};
use reqwest::{Client, Url};
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ListToolsResult, PaginatedRequestParams,
        ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{env, time::Duration};

const GOOGLE_CALENDAR_API: &str = "https://www.googleapis.com/calendar/v3/";
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_PAGES: usize = 5;

struct Calendar {
    events_url: Url,
    calendar_id: String,
    token: String,
    client: Client,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Day {
    date: String,
    time_zone: String,
}

impl Day {
    fn bounds(&self) -> Result<(Timestamp, Timestamp), &'static str> {
        let invalid = "Use a valid calendar date and IANA time zone.";
        let date: Date = self.date.parse().map_err(|_| invalid)?;
        if date.to_string() != self.date {
            return Err(invalid);
        }
        let zone = TimeZone::get(&self.time_zone).map_err(|_| invalid)?;
        let next = date.tomorrow().map_err(|_| invalid)?;
        let start = date.to_zoned(zone.clone()).map_err(|_| invalid)?.timestamp();
        let end = next.to_zoned(zone).map_err(|_| invalid)?.timestamp();
        if start >= end {
            return Err("This local date does not occur in that time zone.");
        }
        Ok((start, end))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EventsPage {
    #[serde(default)]
    items: Vec<Event>,
    next_page_token: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    id: String,
    summary: Option<String>,
    html_link: Option<String>,
    start: EventTime,
    end: EventTime,
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum EventTime {
    AllDay {
        date: String,
    },
    Timed {
        #[serde(rename = "dateTime")]
        date_time: String,
        #[serde(rename = "timeZone", skip_serializing_if = "Option::is_none")]
        time_zone: Option<String>,
    },
}

impl Calendar {
    fn new(mut base: Url, calendar_id: String, token: String) -> Result<Self, &'static str> {
        if calendar_id.is_empty() || token.is_empty() {
            return Err("The calendar ID and token must be configured.");
        }
        base.path_segments_mut()
            .map_err(|_| "Invalid Calendar API URL.")?
            .pop_if_empty()
            .extend(["calendars", &calendar_id, "events"]);
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| "Could not initialize the Calendar API client.")?;
        Ok(Self {
            events_url: base,
            calendar_id,
            token,
            client,
        })
    }

    async fn events(&self, day: &Day) -> Result<Vec<Event>, &'static str> {
        let (start, end) = day.bounds()?;
        let mut cursor: Option<String> = None;
        let mut events = Vec::new();
        for _ in 0..MAX_PAGES {
            let mut url = self.events_url.clone();
            url.query_pairs_mut()
                .append_pair("timeMin", &start.to_string())
                .append_pair("timeMax", &end.to_string())
                .append_pair("timeZone", &day.time_zone)
                .append_pair("singleEvents", "true")
                .append_pair("orderBy", "startTime")
                .append_pair("maxResults", "50")
                .append_pair("fields", "nextPageToken,items(id,summary,htmlLink,start,end)");
            if let Some(cursor) = &cursor {
                url.query_pairs_mut().append_pair("pageToken", cursor);
            }
            let page = self.page(url).await?;
            events.extend(page.items);
            match page.next_page_token {
                Some(next) if !next.is_empty() && cursor.as_ref() != Some(&next) => cursor = Some(next),
                Some(_) => return Err("Calendar returned an invalid page token."),
                None => return Ok(events),
            }
        }
        Err("Calendar returned too many pages for the requested date.")
    }

    async fn page(&self, url: Url) -> Result<EventsPage, &'static str> {
        let unavailable = "The Calendar API did not complete the request.";
        let mut response = self
            .client
            .get(url)
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|_| unavailable)?;
        if !response.status().is_success() {
            return Err("The Calendar API rejected the request. Check the configured calendar and token.");
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| unavailable)? {
            if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
                return Err("The Calendar API response was too large.");
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body).map_err(|_| "The Calendar API returned malformed event data.")
    }
}

impl ServerHandler for Calendar {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let today: Tool = serde_json::from_value(json!({
            "name": "today",
            "description": "Read the configured calendar for a local date. Use the Chum's date and time zone.",
            "inputSchema": {
                "type": "object",
                "required": ["date", "timeZone"],
                "additionalProperties": false,
                "properties": {
                    "date": {"type": "string", "format": "date"},
                    "timeZone": {"type": "string", "description": "IANA time zone, for example America/New_York."}
                }
            }
        })).expect("tool definition");
        Ok(ListToolsResult {
            tools: vec![today],
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if request.name != "today" {
            return Err(ErrorData::invalid_params("Unknown tool.", None));
        }
        let day: Day = serde_json::from_value(request.arguments.unwrap_or_default().into())
            .map_err(|_| ErrorData::invalid_params("Use date (YYYY-MM-DD) and timeZone.", None))?;
        let result = match self.events(&day).await {
            Ok(events) => CallToolResult::structured(json!({
                "calendarId": self.calendar_id,
                "date": day.date,
                "timeZone": day.time_zone,
                "events": events
            })),
            Err(message) => CallToolResult::structured_error(json!({"message": message})),
        };
        Ok(result.into())
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let id = env::var("CALENDAR_ID").unwrap_or_else(|_| "primary".into());
    let token = env::var("CALENDAR_TOKEN").map_err(|_| "Missing CALENDAR_TOKEN.")?;
    let calendar = Calendar::new(
        Url::parse(GOOGLE_CALENDAR_API).expect("fixed endpoint"),
        id,
        token,
    )?;
    let running = calendar.serve((tokio::io::stdin(), tokio::io::stdout())).await?;
    running.waiting().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        extract::{Path, Query},
        http::{HeaderMap, header},
        routing::get,
    };
    use std::collections::BTreeMap;

    #[tokio::test]
    async fn s_124_reads_two_provider_pages_across_a_daylight_saving_transition() {
        let app = Router::new().route(
            "/calendar/v3/calendars/{calendar}/events",
            get(
                |Path(calendar): Path<String>,
                 Query(query): Query<BTreeMap<String, String>>,
                 headers: HeaderMap| async move {
                    assert_eq!(calendar, "team calendar@example.test");
                    assert_eq!(headers[header::AUTHORIZATION], "Bearer calendar-test-token");
                    assert_eq!(query["timeMin"], "2026-03-08T05:00:00Z");
                    assert_eq!(query["timeMax"], "2026-03-09T04:00:00Z");
                    assert_eq!(query["timeZone"], "America/New_York");
                    assert_eq!(query["singleEvents"], "true");
                    assert_eq!(query["orderBy"], "startTime");
                    let page = match query.get("pageToken").map(String::as_str) {
                        None => include_str!("../fixtures/events-first.json"),
                        Some("second-page") => include_str!("../fixtures/events-next.json"),
                        _ => panic!("unexpected page"),
                    };
                    ([(header::CONTENT_TYPE, "application/json")], page)
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Url::parse(&format!("http://{}/calendar/v3/", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let calendar = Calendar::new(
            base,
            "team calendar@example.test".into(),
            "calendar-test-token".into(),
        )
        .unwrap();
        let day: Day =
            serde_json::from_value(json!({"date": "2026-03-08", "timeZone": "America/New_York"})).unwrap();
        let events = serde_json::to_value(calendar.events(&day).await.unwrap()).unwrap();
        assert_eq!(events[0]["summary"], "Inventory count");
        assert_eq!(events[0]["start"], json!({"date": "2026-03-08"}));
        assert_eq!(events[0]["end"], json!({"date": "2026-03-09"}));
        assert_eq!(events[1]["start"]["dateTime"], "2026-03-08T09:30:00-04:00");
        assert_eq!(
            events[1]["htmlLink"],
            "https://calendar.google.com/calendar/event?eid=sample"
        );
        assert_eq!(events.as_array().unwrap().len(), 2);
        server.abort();
    }

    #[test]
    fn rejects_bad_time_zones_and_skipped_local_dates() {
        for time_zone in ["Not/A_Time_Zone", "Pacific/Apia"] {
            let day: Day =
                serde_json::from_value(json!({"date": "2011-12-30", "timeZone": time_zone})).unwrap();
            assert!(day.bounds().is_err());
        }
    }
}
