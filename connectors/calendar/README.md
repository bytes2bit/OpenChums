# Google Calendar connector

Read the events that overlap a local date in a configured calendar. The ordinary stdio MCP tool
`calendar.today` takes `date` in `YYYY-MM-DD` and an IANA `timeZone`. Its result preserves
all-day dates, timed event offsets and source links when available.

Build `openchums-connector-calendar`, put it on the daemon's connector path and install
`package/`. Configure `calendar_id` (defaults to `primary`) and supply a Google OAuth
access token through the connector's secret field `calendar_token`. Use the
`calendar.events.readonly` scope. Enable the package and `calendar.today`. When the access
token expires, replace it through connector configuration.

`cargo test -p openchums-connector-calendar` checks paging, access-token transport and the
time bounds of a daylight-saving transition against synthetic responses matching the published API.
[Google Calendar events.list](https://developers.google.com/workspace/calendar/api/v3/reference/events/list)
