# Changelog

All notable public changes to SPLogbook. This file records what users and packagers need;
it is not a development log.

Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versioning:
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Current state: **public stable `1.5.0`** (2026-12-23, tag `v1.5.0`); the previous stable
releases are `1.4.1`, `1.4.0`, `1.3.0` and `1.2.0`.

---

## [Unreleased]

### Added

- Transmit state in the status bar and in the VFO panel, in words: receive, turning TX on, transmitting,
  turning TX off, "TX unknown". Until now a state that was not known looked like receive. A transmission
  from the microphone of the radio is shown too.
- "TX state" window: which radio, since when, why, and what the radio said last. "Send PTT OFF and check"
  removes the block when the radio answers that it receives. For a radio that does not answer, the operator
  can confirm receive after checking the radio; before, only restarting the CAT connection helped.
- "STOP TX" button and the command "STOP transmitting" in the Command Palette end the voice keyer, CW, PTT
  on every radio and the transmission of WSJT-X, JTDX and JS8Call. They work also while typing and with a window open.
- CAT settings: the longest transmission from the program, from 30 seconds to 10 minutes (3 minutes by
  default, as before). It cannot be switched off. The status bar counts down the last 30 seconds.
- CAT diagnostics: times from `PTT OFF` to the radio and to the confirmed receive, the number of cancelled
  `PTT ON` requests, the time limit and the confirmations of the operator.
- **One upload queue for LoTW, eQSL, Club Log, QRZ, HamQTH, HRDLog and Wavelog/Cloudlog**, kept in the log
  database. "Send every QSO right after it is saved" can be switched on for each service; LoTW collects
  QSOs into one batch. The queue window gives a reason for every waiting QSO. When a service does not
  answer, the program does not guess: it says that the result is not known and lets the operator check,
  send again or treat the QSO as sent. A refused login stops the service after one request.
- The state of every service is kept with the QSO. A QSO changed after sending is marked, and before the
  first upload of an older log the program asks what to do with the old QSOs.
- LoTW and eQSL: "Download new" fetches only the new confirmations, optionally once a day at the start (off by
  default). The result says what each one gives (new country, band, zone), what could not be matched and
  why, and which empty fields can be filled as one change that can be undone. Confirmations without a QSO
  wait and are matched again after an ADIF import or a corrected QSO.
- QRZ: confirmations and a comparison of both logs (only here, only there, different). Missing QSOs can be
  added to the queue or imported after a preview. It needs a QRZ subscription. A QRZ confirmation does not
  count for awards.
- Club Log: the new API with a token kept in the system keyring, "Check the connection", results for
  every QSO and a common counter of the service limits. The program shows which QSOs are in the logs of
  other stations (this is not a confirmation) and who asks for a card (OQRS). The older way with an e-mail
  and a password keeps working. The callsign of the account goes to Club Log with every request, because
  the service requires it.
- Wavelog and Cloudlog: "Check the connection" shows the program, the rights of the key and the station
  profiles to choose from. From Wavelog new QSOs can be downloaded (with a preview before the import)
  and, separately, confirmations, each kind into its own field.
- "Confirmations and services": one table with the last download, the numbers and what needs a decision,
  and "Download new from all", one service after another. The QSL column and the QSO details show the
  state of every service with signs and words. New log filters find the QSOs confirmed in QRZ and those
  that are in the log of the other station in Club Log.
- "What I can still confirm": QSOs that would give a new DXCC country or band, with a hint how the station
  confirms (LoTW, manager, Club Log, eQSL AG).
- ADIF import runs in the background with progress and a stop button. The log can be used in the meantime.
- WSJT-X / JTDX: a "Stations" view with one row for every station heard: what it is doing (CQ, calling
  you, in a QSO, finishing), whether and why it is needed, country, locator, distance, azimuth, SNR,
  LoTW, eQSL AG, contest status and whether it hears you. Columns can be chosen, moved and sorted.
  Filters say how many stations they hide, and a station can be hidden for an hour, a day or for good.
  A CQ directed to someone else and a grid square new on the band are marked. The previous list of
  messages is the "Decodes" view.
- WSJT-X / JTDX: a "To call" list of stations chosen by the operator, from the station list, from FT8 and
  FT4 spots or typed. It shows whether each one can be called now and why not. "Call" answers the
  latest CQ once; "Call next" shows the callsign before the click. During a running contact a second
  click is needed. The program suggests needed stations but never adds or calls one by itself. A logged
  QSO takes the station off the list, and the list is empty after a restart.
- World map and azimuthal map: a "Grid squares" layer. It shows the squares heard by WSJT-X / JTDX in
  the last 15 or 60 minutes or since the start, stronger for more stations, or the squares worked and
  confirmed on a chosen band with a separate mark for those heard now and not worked. Pointing at a
  square lists its stations; a click limits the station list to it. Off by default.
- FLDigi: a contact logged in FLDigi can be saved here at once (UDP log broadcast of FLDigi, off by
  default). The contact also stays in the log of FLDigi, and the same contact arriving twice is stored
  once. During a contest it belongs to the running session. Its place of origin is "FLDigi" in the
  history.
- FLDigi: optional reading of its state once a second (frequency, mode, receiving or transmitting) and
  "Copy from FLDigi to the entry form". Fields already filled in are asked about one by one, and a
  report that FLDigi does not have is never invented. The program never makes FLDigi transmit.
- JS8Call window: the state of the connection, the stations heard with their rating, country, distance
  and azimuth, and the messages to you, to your groups and the others. Unread messages to you are
  counted, and a sound can announce them. Nothing is written to the disk.
- JS8Call: "Put into JS8Call" fills its transmit box, and the program checks what is really there.
  "Transmit" and "Transmit a heartbeat" work only after consent in the settings (off by default) and only with
  JS8Call on the same computer: one click is one command, with the exact text shown before. When the
  connection breaks, the program says that it is not known whether the message was sent and does not
  repeat it. "Stop transmitting" works from API 3.0 of JS8Call.
- JS8Call: stations heard can appear on the spot list (off by default) and in spot alert rules.
- eQSL AG: the list of stations with Authenticity Guaranteed is downloaded together with the other
  reference files, only on a click. It is shown and filtered in the station list, the cluster, the band
  map and the contest window, and can be a condition of a spot alert rule.
- Spot alerts can come from WSJT-X / JTDX decodes without putting them on the spot list, and there is a
  new condition "The station is calling me". Both are off by default.
- WSJT-X / JTDX: "Stop transmitting" and "Finish and switch off" for every connected program, also in
  the Command Palette and as shortcuts without a default key. They work at any time, and the program
  warns when the transmission is still enabled after 4 seconds.
- WSJT-X / JTDX: the window shows the state of every connected program: Tx enabled, transmitting,
  stopped by the Tx watchdog, Fox, Hound and contest modes. After connecting, the list fills with the
  decodes already present in the program.
- Spot settings: a switch that shows WSJT-X / JTDX CQ decodes in the cluster spot list and
  the band map (off by default; switching it off removes the spots that came only from
  WSJT-X).
- Reverse Beacon Network spots through the connected DX Cluster node: a switch in the spot
  settings (off by default) sends the node the command that turns skimmer spots on or off
  (DX Spider and CC Cluster, recognised from the node greeting or chosen by hand). An AR
  Cluster node gets no command: the operator sets skimmer spots there with their own filter.
  A skimmer report does not replace the comment of a human spot, so `UP 2` still sets split.
  The tooltip of such a spot shows the best SNR, the speed, the number of skimmers and the
  distance to the best one.
- Cluster spots have two new marks: `◊` new slot (the entity is worked on this band and in this
  mode, but not together) and `○` unconfirmed (worked, but the entity, the band or the mode has
  no paper QSL or LoTW confirmation; eQSL does not count for DXCC). Plugins get them in
  `on_spot_badge` as `new_slot` and `unconfirmed`.
- "Why needed" in the cluster table: the tooltip of a callsign lists the state of the country,
  the band, the mode class and the slot (missing, worked without a confirmation, confirmed), and
  says when the same station is already in the log. An unknown band or mode is shown as unknown.
- Spot settings: which confirmation counts (card or LoTW, LoTW only, card only, any including
  eQSL), which marks are shown (a switched-off mark gives way to the next one that fits) and
  which bands count as a new band or a new slot.
- Status filter of the cluster spots: all, needed only, needed and not confirmed, hide worked, or
  an own selection. The number of spots it hides is shown above the table, and nothing is hidden
  before the journal is loaded.
- Band map: every spot has the mark and the colour of its status, a tooltip with the frequency,
  the age, the spotter and the "why needed" text, and the station list below has the same marks.
  A spot first reported less than 3 minutes ago is bold, older ones fade with age. The status
  filter of the cluster list applies here too and can be switched off for the band map only.
- `Ctrl+J` / `Ctrl+Shift+J`, two buttons on the band map and two commands in the Command Palette
  tune to the next / previous needed station on the VFO band, in the same way as the `QSY` button.
- Contest statuses on spots. During a contest session the cluster list, the band map, the world map
  and the list in the contest window show `⚑⚑` double multiplier, `⚑` multiplier, `⚐` possible
  multiplier, `✚` new QSO, `⊗` duplicate and `−` not counted, by the same rules as the score and
  only from the QSOs of the session. A new country keeps its `⭐`. A multiplier that the callsign
  does not reveal (state, province, DOK, zone in a large country) is only "possible"; the tooltip
  says why and what the station sent in an earlier QSO. A switch in the spot settings brings the
  award marks back. Contests without verified rules and custom contests show only new QSOs and
  duplicates.
- Contest filter (all, multipliers only, hide duplicates and uncounted). It replaces the award
  filter during a session; the award filter returns unchanged afterwards.
- Contest window: a table of the stations available now on each contest band (new QSOs,
  multipliers, possible multipliers). A click on a number sets the filter and the band and does not
  tune the radio.
- **Settings → Notifications**: three separate switches for the new-entity alert of cluster spots,
  the sound after a saved QSO and the band opening alert. All are on by default and are stored in
  the settings. Before, one switch that was not saved turned off all three.
- WSJT-X window: marks for a new mode, a new slot and a worked but unconfirmed station.
- Alert rules for spots. A rule has conditions that must all hold: the award or contest status,
  callsign patterns with `*` and `?` and exclusions, bands, mode class, countries, continents, the
  source of the spot, human reports only, the number of independent reports, the continent of the
  spotter, the distance of the nearest skimmer, a text in the comment, POTA / SOTA, the last LoTW
  upload of the station, and the own callsign on the cluster ("someone hears me"). It also has its
  own message, sound and repeat interval. Seven rules are ready; only "New country (ATNO)" is on, so
  the program alerts as before. A rule from a newer version that this one does not understand is
  switched off and kept unchanged.
- Protection against a flood of alerts: a rule stays silent about the same station on the same band
  and mode class for its interval (15 minutes by default), several matching rules give one alert,
  sounds and messages have a limit per minute, and one message sums up the rest. Alert messages
  never push out warnings and errors. Old spots do not alert: a report older than 10 minutes or
  from before the connection to the node, and the `sh/dx` history of the node.
- Alert sounds can be muted for a time, until revoked or in quiet hours, also across midnight. No
  alert sound plays while the station transmits (radio, voice keyer, CW, WSJT-X).
- The list of LoTW users is read in the background from the file that **Update online databases
  (SCP, LoTW)** downloads. A damaged download does not replace the previous list.
- **Spot alerts** window (button in the cluster panel with the number of unread alerts, and the
  Command Palette). Rules can be added, edited, reordered, duplicated and deleted with undo. A
  preview shows how many spots in the list match the rule now and which condition a chosen spot
  does not meet, without a sound and without an entry in the history.
- Alert history: the latest 200 alerts with the time, the status, the rules and the conditions that
  caused each one. A button tunes the radio like a click on the spot; an entry says when the spot is
  no longer in the list or the station is already worked.
- "LoTW: last upload" date in the tooltip of a spot and in the cluster list, and a filter "LoTW
  users only" for the list and the band map. The number of spots it hides is shown, and without the
  list it hides nothing.
- Plugins: a new hook `on_spot_alert(dx_call, freq_khz, band, mode, status, rules)`.
- Commands in the callsign field of the entry form, the compact window and the contest window, for
  a QSO without a mouse. `14025.1`, `025.1`, `74`, `0`, `+2` and `-3` set the frequency; `CW`, `SSB`,
  `FT8`, `PSK31` and other names the mode; `20M` the band; `UP 2`, `DOWN 1`, `SPLIT 14205`, `SPLIT +5`,
  `SPLIT`, `NOSPLIT` or a frequency with `Ctrl+Enter` the split; `RUN` and `S&P` the contest mode; `SPOT`
  and `SPOTME` open the spot window (they never send a spot); `HELP` lists all commands. The exact
  effect or the reason for a refusal is shown below the field before `Enter`. A command never
  transmits and is never saved
  as a callsign; a command that changes the radio is refused while the radio transmits and outside the
  amateur bands. `SP6ABC`, `FT8WW` or `2M0ABC` are always callsigns.
- `OPON <callsign>` / `OPOFF`: another operator at the station. New QSOs get the field `OPERATOR`,
  saved QSOs do not change. The operator is shown in the status bar and in the contest window. When
  the list of operators in the Cabrillo categories is empty, the line `OPERATORS` is built from the
  QSOs.
- Call History in the contest window: a text file in the N1MM Logger+ format (comma or semicolon,
  `!!Order!!`, `# contest`). It is checked and copied in the background; a summary lists the
  skipped lines with the reason, the unknown columns and the unknown directives. Leaving the
  callsign field (`Space`, `Tab`, `Enter`) fills an empty exchange with what the station sent in the
  same contest before, from the own log first and then from the file. Only elements that are known
  and certain are filled: never the report or a serial number of the station, and for a portable
  station the place is only a hint. Filled text is marked until it is changed or saved, a different
  received value is pointed out and nothing typed by the operator is changed. All other columns are
  shown for the station.
- A typed exchange finds the callsign: two matching elements (or one and a part of the callsign)
  list the stations from the log and the file.
- A Call History file can be written from the own log.
- Theme personalization: colours of the spot statuses. Three sets (from the theme, colour-blind
  safe, like N1MM) and an own colour for each status. A colour with a contrast below 4.5:1 is not
  used and the window says why; two nearly equal colours give a warning.
- Cut numbers in the received exchange on CW: `5NN A5`, `5NN15` and `5NNTT1` are read as `599 15`,
  `59915` and `599001` (`T O` = 0, `A` = 1, `U` = 2, `V` = 3, `E` = 5, `B G` = 7, `D` = 8, `N` = 9).
  Only numeric fields are read this way. A field that can be a state, a province or a number keeps
  its literal meaning, and the preview shows the other one. The log, Cabrillo and the score get
  digits. `5NN` in the received report of the entry form is saved as `599`. Sending is unchanged.
- "Worked" panel at the callsign field of the entry form and in the contest window: every band on CW,
  phone and digital modes for the station and for its country (`●` confirmed, `○` worked, `·` not
  worked), the current band and mode in a frame and the last QSO. The confirmation that counts is the
  one chosen in the spot settings. In a contest each band also has the same status as a spot of the
  station. A click on a cell shows its QSOs in the log; the panel works from the keyboard and can be
  collapsed. An unknown country has no columns, and nothing is shown until the log is loaded.
- Callsign suggestions in one list with the reason for each: callsigns that start with the entry,
  callsigns that contain it, corrections; with an equal fit a recent spot on the band goes first,
  then Call History, the own log and `MASTER.SCP`. `?` in the entry stands for one character
  (`SP?INA`) and can never be saved. `Ctrl+G` inserts the best suggestion. The compact window has the
  list too.
- Undo and redo of every change of the log by the operator: an edit, a deletion, a bulk change and a
  restored version. They are read from the change history in the database, so they also work after a
  restart, separately for each log. Undo returns only the fields of that change: a confirmation or an
  upload mark that arrived later stays. When the same field was changed later by another source, the
  program shows both values and asks.
- A deletion of more than 2048 QSOs can be undone until the program is closed, also after another log
  was opened. When some of these QSOs are already back in the log, the program says how many and
  restores only the remaining ones, without duplicates. Its copy stays in the **Change history** window
  also after a refusal, an error or a skipped undo.
- **Change history** window (log menu, menu of a QSO and the Command Palette): what changed, when and
  where the change came from (form, edit, import, LAN, LoTW and eQSL confirmations, undo). An earlier
  version of a QSO can be restored, also of a deleted one.
- Work in the log table without a mouse: `Tab` enters the table, arrow keys move between cells, `Enter`
  or `F2` corrects a cell in place with the same checks as the edit window, `Space` and `Shift+arrows`
  select, `Shift+Enter` changes one field in many QSOs with a preview and a single undo, `Esc` returns
  to the callsign field. `Ctrl+O` corrects the last QSO from the callsign field and `Ctrl+Shift+L` goes to
  the table. A screen reader reads the active cell.
- Keyboard shortcuts can be changed, turned off and restored in a window that finds an action by its
  name or by a pressed key and shows a conflict before saving. An N1MM+ style set, export and import
  to a file. A key that transmits needs consent. The PTT shortcuts cannot be changed or taken over,
  also by an imported file or edited settings.
- Command Palette: finds a name from a few of its letters and shows the matching ones, has the recently
  used commands at the top (can be cleared or switched off) and also finds windows, pages, layout and
  station profiles, logs, settings and commands of the callsign field with their effect. A command
  that is not available says why. A command that transmits must be chosen with the down arrow or the
  mouse; `Enter` alone does not run it.
- Layout profiles can also switch the radio, the CW keyer and the plugins. The current CAT and CW
  settings are saved as named sets, and a profile points to them by name; without that it changes
  only the layout, as before. The changes are listed before the switch, the switch is refused while
  the station transmits, and a connection comes back only if it was on. When the new radio does not
  answer, the program says so and does not return to the previous one.
- Plugins can be turned on and off one by one in the plugin manager.
- Space weather comes from NOAA SWPC (`services.swpc.noaa.gov`): solar flux, sunspot number, Kp and
  A, X-ray flux with the latest flare, the R, S and G scales with their outlook, a Kp forecast and
  charts of the last 30 days. The program reads it by itself in the background every 15 minutes
  (daily tables every 3 hours) and sends nothing about the operator. Every number shows its age; an
  outdated or missing value is marked and is never used in the band forecast. SFI, A and K can also
  come from WWV lines of the DX cluster. A message about a geomagnetic storm or a radio blackout can
  be switched off in **Settings → Notifications**.
- WWFF: activation spots and announced activations (agendas) from `spots.wwff.co`, off by default,
  with the reference on the spot, in the tooltip, in the alert rules and in the plugins, like POTA.
  The entry form has a field for the WWFF reference of the other station.
- "Who hears me" in the PSK Reporter tab: the receivers that reported the callsign of the station in
  the last 24 hours, with the country, distance, azimuth, band, mode, SNR, age and source, and a
  summary for each band. RBN skimmers from the DX cluster are in the same list. Asking PSK Reporter is
  off by default.
- Reporting own QSOs to PSK Reporter, off by default and with a preview of the data. Only QSOs saved
  by hand in the entry form or in the contest window are reported, at most one packet every 5 minutes.
  CW, SSB and AM are covered by the consent; FM, RTTY and PSK have separate switches. Switching one of
  them off withdraws its waiting reports at once. Mode names of a radio (`CW-U`, `FM-N`, `AM-N`) count as
  CW, FM and AM; data variants (`USB-D`) are not reported. FM is off, because
  most FM contacts go through a repeater, and then the repeater is heard, not the station. The satellite
  segments (10 m to 13 cm) and the FM repeater segments of 10 m and 2 m in the IARU Region 1 band plans
  are not reported in any mode. On other frequencies the program does not know whether a contact went
  through a repeater or a satellite. See `docs/PSK_REPORTER_CONTRACT.md`.
- **Calendar and announcements** window (spots menu and Command Palette): contests and DXpeditions from
  `.ics` files chosen by the operator, and the WWFF agendas. Views: now, today, 7 days, everything.
  Loading a calendar again replaces it and lists what was added, removed and changed. A DXpedition
  shows the country, the distance, the azimuth and the bands on which it is needed; one click
  prepares an alert rule that is saved only after a review. Reminders before the start respect the
  quiet hours of the alerts. The program downloads no calendars.
- **Data sources** window (settings menu and Command Palette): what the program connects to in the
  background, what it sends, the last successful read, the next query and the last error. One button
  turns off all background queries.

- World map: an **azimuthal view** centred on the station, next to the flat map (switch in the map
  toolbar and in the Command Palette, remembered). It has land, the locator grid, night and twilight,
  azimuths every 30° and distance rings in the unit from the settings. Both views have the names of the
  continents and both paths to the other station: the short one solid, the long one dashed, each with
  its azimuth and distance.
- World map: the direction of the antenna from the rotator (a filled triangle) and the direction to the
  other station (an open circle) are two different marks. The width of the beam is now a setting.
  Without data from the rotator only the outline of the beam is drawn.
- World map: a click on an empty place, `Enter` on the map or a Command Palette command shows a card of the
  point: locator, country (approximate, by the centres from the country files), light, azimuth and
  distance of both paths, and two buttons that turn the antenna. The click itself turns nothing.
- "Who hears me" on a map: both views of the world map have a layer (off by default) with the receivers
  that reported the station, and the same map is above the list in the PSK Reporter tab. A square is PSK
  Reporter and a diamond is RBN; the colour is the band. RBN gives no locator, so a skimmer is drawn as an
  open mark in the centre of its country, its distance and azimuth are marked "about", and it is never the
  farthest receiver. Receivers with an unknown prefix are counted next to the map.
- "Who hears me": reports of the last 15 minutes, 60 minutes or 24 hours, and a table of eight directions
  for each band with the number of receivers, the farthest one and the time of the last report. A chosen
  direction is highlighted on the maps.
- **Antenna and power comparison** window (spots menu and Command Palette): the operator says what is
  connected now, and the program compares the SNR at the same receiver before and after each switch, for
  each band and separately for PSK Reporter and RBN. It shows the median difference, the middle half of the
  results, the number of pairs and receivers, eight directions and a careful verdict ("too few data", "no
  clear difference" or the better state). The state is changed by one click, from the Command Palette or
  with a shortcut (no key by default). Collecting is off after every start and the reports stay in memory.
  For RBN the window tells when a new report on the same frequency is possible. See
  `docs/ANTENNA_COMPARISON.md`.
- `MY_ANTENNA`: a switch in the same window, off by default, writes the chosen antenna to new QSOs from the
  entry form and the contest window.
- **Where to call now?** in the Operator Assistant window: at most five needed stations from the spots of the
  last 15 minutes (can be changed), each once, on its best band. Each one says why: the new entity, band,
  mode, slot, reference or contest multiplier; who hears it closest to the station; whether the own signal
  was reported near it on this band in the last hour; the propagation model; and twilight on the low bands.
  The points of every part can be unfolded and add up to the result; missing data is named and takes no
  points away. "Go to it" tunes like a click on the spot, and separate buttons turn the antenna along the
  short or the long path. Nothing is tuned or turned without a click, and the list does not change its order
  under the pointer or the keyboard focus. Bands and modes without a transmitter can be switched off, and a
  station can be hidden for an hour. The stations of the list are marked on the world map.
- "Manual time" in the entry form for copying old contacts from a paper log. The date and time can be typed
  in a short way (`1413`, `7` for another minute of the same hour, `24` for a day of this month, `+` for the
  next day) and stay for the next QSO, together with the band, mode and frequency. The result is shown before
  the save, an earlier time asks about the next day, and a moment in the future or a date that does not
  exist blocks the save. The end of the QSO, the own locator and the antenna can be given too. The switch
  is above the callsign field, in the command palette and under `Ctrl+Shift+T`; a start is always "Live".
- A contact entered with manual time is not treated as a current one: the radio does not change the entry,
  and the QSO is not sent to PSK Reporter or N1MM, does not confirm the propagation forecast and does not
  enter the running contest unless the operator asks for it. A click on a spot, an answer in WSJT-X, fetching
  from FLDigi and saving in the contest window first ask about going back to live. The same contact
  already in the log (within five minutes) is shown before the save. Uploads, awards and Multi-Op work as
  before.
- POTA, WWFF and SOTA references of both stations in the entry form and in the QSO edit window: the
  column "Other station" and the column "My station", which are never mixed. New are the park of the other
  station, which a clicked spot already filled in without showing it, and the own WWFF area. Several POTA
  parks can be typed or pasted as a list and each counts for the awards. A new reference and a wrong format
  are marked next to the field before the save.
- "Fields" in the entry form chooses which reference fields are shown. All are shown by default, and
  a hidden field appears while it has a value, for example from a spot.
- Plugins can read and set `my_wwff_ref`.
- **Own callsign, operator and locator in every QSO.** New QSOs from the form, contests, digital programs and
  the REST API store them. LoTW, eQSL and the other services get the callsign the QSO was made with.
- Logbook window: a logbook can be edited (name, callsign, operator, locator, PGA, description). Deleting one
  first shows how many QSOs it holds and how many wait for upload, and asks which logbook takes them.
- **"Log check" in the Log menu** finds faults in old QSOs: 14.025 MHz written by older versions, a frequency
  outside the band, confirmations stored as `V` or `y`, missing own data, a wrong date, JS8 with `+0` both
  ways. It shows every value now and after the repair and changes only the ticked QSOs. The database is copied
  first, and the whole repair can be undone with one command, also after a restart.
- Kenwood TS-890S and TS-990S over the network: "KNS account" and "KNS password" in the CAT settings. The
  password is kept only in the system password store. The window tells apart no connection, a login that the
  radio needs and a refused login.
- **Update of the log database in a window.** After installing a version that stores the log in a new form,
  the program explains the change, starts after "Update" and shows the current step, the copy and the time.
  Until now it could work for half a minute without any window.
- Station profile: the own WWFF area, next to SOTA and POTA.
- **Czech, Slovak and Ukrainian**: the whole interface, the manual and the texts of the built-in plugins. They are
  marked `beta`, because no speaker of these languages has checked them yet. The terms and their sources are in
  `docs/TRANSLATION_GLOSSARY.md`.
- "Report a translation error…" in the language menu opens a GitHub form in the browser with the language and the
  program version filled in. The program itself sends nothing.
- CSV export: columns for the WWFF areas, the own callsign and the operator, and "Safe for spreadsheets" (on
  by default), which stops a spreadsheet from running a text as a formula.
- RDA district, DOK and "another award programme" with its number in the QSO form and in the editor. RDA and DOK
  appear by themselves for stations of their countries; you can also show them always or never. The awards window
  lists the worked and confirmed DOKs per band.
- "Add an ADIF field" in the QSO editor: find a field by name and enter its value, which the program checks.
- CSV export: choose the columns and their order; the program remembers them. The current view follows the
  advanced filter too. Quick search also finds the new fields.
- Multi-Op: a QSO deleted or corrected at another station is a proposal. Your log changes only after you accept it,
  and you can undo it. The window lists the differences and says when the stations have different active logs.
- A QSO from WSJT-X, JTDX or JS8Call on another computer waits for your decision. Accepted addresses are kept in the
  settings.
- The result of a program update is shown after the next start: finished, not installed, restored, or to be finished
  by hand with the folder of the copy.
- Plugins need your permission to turn the antenna or to change the fields of the QSO being entered.
- "Retry" and the reason when rows of the log cannot be read.
- A station photo is shown after you press "Show the photo". The server with the photo sees your IP address, so the
  program does not download photos by itself.

### Changed

- ADIF export: a QSO with a WWFF area gets `SIG=WWFF` + `SIG_INFO` (`MY_SIG` for the own area) besides
  `WWFF_REF`, because WWFF Logsearch reads only this pair. When the same side has a POTA park, `SIG` stays
  with POTA. An activity from an imported file is not changed.
- The online services window opens on "Confirmations and services".
- QRZ, HamQTH, HRDLog and Cloudlog receive one QSO in a request, Club Log up to 100 with a token.
- The file `upload_queue.json` is moved into the database once and renamed. Interrupted uploads of earlier
  versions can be resumed.
- The Operator Assistant is a module like the statistics or the awards: it can be a window or a docked
  tile, it is remembered as open or closed, and it belongs to the station profile. The box "Always visible"
  is removed, because the program saved the open or closed state over it.
- The propagation panel has data again: NOAA SWPC replaces HamQTH, which was disabled in `1.4.0`. The
  latitude of the auroral oval, which only HamQTH gave, is no longer shown.
- All background queries share one limiter. The time of the last query is saved, so a restart, clicks
  or a computer clock moved back do not shorten the interval, and `Retry-After` of a service is respected.
- PSK Reporter: the old switch, which never sent anything, is removed. The new switches are off.
- A click on a spot in the contest window fills the exchange from the same contest only, by the same
  rules as the callsign field. Before, it used the oldest QSO with the station from any contest,
  with its report.
- The marks of cluster spots are computed in the background from the award counters of the
  active journal and follow a saved, edited, deleted or imported QSO at once. Modes count as CW,
  phone or digital, as in the DXCC award, so FT4 after FT8 is not a new mode. Until the journal
  is loaded a spot has no mark, instead of a false "new entity". A spot outside the amateur
  bands is compared by entity and mode only, so it is no longer shown as a new band.
- 60 m no longer counts as a new band or a new slot by default, because the ARRL rules do not
  accept 60 m contacts for any award, including DXCC. The same applies to the bands without a
  DXCC single-band award (2190, 630, 4 and 1.25 m, 33 cm). Every band can be switched on or off
  in the spot settings.
- The legend of the spot marks lists every mark, also `◊` and `○`, and is the same in the cluster
  settings and on the band map.
- Band map labels that do not fit are hidden in the `+N` marker from the least important status,
  so a new entity is no longer covered by worked stations. The tooltip of the marker is sorted by
  importance. The station list draws only its visible rows.
- A screen reader gets the number of spots by status on the band map.
- During a contest session `Ctrl+J` / `Ctrl+Shift+J` tune to the next / previous multiplier (or, when
  set, to every station still to work), and `DUPE!` in the entry form follows the contest rules and
  uses only the QSOs of the session.
- The spot list in the contest window draws only its visible rows and, during a session, shows only
  the contest bands. On an SDR panadapter a spot has the colour of its contest status, readable on
  its dark background with every theme of the program.
- The legend of the spot marks shows every mark in its colour.
- The new-entity alert and the marks in the WSJT-X window use the same rating as the mark of a
  cluster spot, with the same settings (which confirmation counts, which bands count), so they no
  longer differ. A spot that arrives before the journal is loaded is checked after the load if it is
  still listed and not older than 10 minutes. The marks follow a saved QSO and a journal change.
- The bell in the cluster panel turns off only the spot alerts.
- Plugins: `on_band_opened` runs also when the band opening alert is switched off.
  `on_wsjtx_decode` keeps its values; a new mode, a new slot and an unconfirmed station are `other`.
- Contest scoring of mobile stations follows the rules of the organisers, so the claimed score of a
  log with such QSOs can be lower than before: in CQ WW (CW, SSB and RTTY) a maritime mobile station
  (`/MM`) counts only for the zone multiplier, not for the country, the WAE entity or the state; in
  ARRL DX a `/MM` or `/AM` station gives a station from the USA or Canada points without a
  multiplier; in All Asian DX a `/MM` station gives no multiplier, and a station from Asia gets for it
  the points of a QSO between two Asian stations. The other contests score as before.
- The contest window reads the session and calculates the score in the background, so the window
  does not pause after a logged QSO. Until then it shows the previous score of the same session.
- A digital mode chosen in the entry form stays when the radio reports a data mode.
- A callsign made only of digits and `+ - . ,` is not saved.
- Saving an edited QSO writes only the corrected fields on the current record. When the same field
  changed in the log in the meantime, the program asks which value to keep.
- A layout file from another person brings only the names of CAT and CW sets and plugins. They have to
  be confirmed before the first switch; passwords and radio settings are never in the file.
- SOTA online data stays off until the SOTA service gives its consent, which it requires before a
  program connects to it. The plugin function `sota_lookup` still exists and answers with this
  reason; the program sends no request, also with old settings. References typed by hand, imported
  or exported are not affected.
- Changing the callsign of the station or of a logbook concerns new QSOs only. Older QSOs without an own
  callsign first get the former callsign of their logbook.
- A different callsign in the settings and in the logbook found at the start is not such a change. `1.5.0`
  wrote the callsign to the logbook only when leaving it, so the program cannot know which of the two is
  right for the QSOs saved without an own callsign. It asks once: how many QSOs, from which dates and both
  callsigns, with "Decide later" as the default. Until the answer these QSOs are not sent to the services,
  the queue says what they wait for, and ADIF and ADX files leave their own callsign out with a warning.
  New QSOs get the callsign from the settings. Without such QSOs nothing is asked.
- The LAN secret of Multi-OP and the QRZ.com and Club Log keys are hidden, with a "Show" button.
- The first start on Linux begins in the language of the system, or in English when the program does not have it.
  Existing settings keep their language. A language code that this version does not know now means English instead
  of Polish.
- First-run wizard: the content scrolls and the buttons stay visible on small screens and with larger text.
- Buttons and messages no longer use characters that some systems cannot draw, and buttons with only an icon
  have names for screen readers.
- Cabrillo: a contest name is checked before it is trimmed, and a single operator with two or unlimited
  transmitters is refused.
- QSL cards: a wrong or incomplete date in the filter is shown as an error. Cards are prepared in the
  background and the PDF file is replaced only when it is complete.
- Awards follow the current official rules: WAC has six continents and shows Antarctica separately; RDA needs a
  station from a country of the award and an existing district; the WAE and CQ Marathon lists of countries are the
  official ones. Some counters can therefore change after the first start. The QSOs themselves are not changed.
- A station with `/MM` or `/AM` has no country, zone or continent and gives no award credit, unless you or the ADIF
  file say otherwise.
- Contests: CQ WPX with two or more transmitters numbers every band from 001; WAG counts a multiplier once in CW and
  once in phone on each band; All Asian DX SSB has 160 m. Deleting an own contest and resetting the numbering ask
  first and can be undone.
- Duplicates in the log are searched in the background, deleted only after a question, and the deletion can be undone.
- A temporary log (when the database could not be opened) says so all the time, makes no backup of another file and
  offers to save its QSOs to ADIF before the program closes.
- ADIF export: program fields that the standard requires to be declared are declared in the header of the file.
- "Transmit" and "send" are two different words in every language: "Transmit" switches the transmitter on, "send" passes
  data to a service. JS8Call buttons and contest macros had the wrong word in most languages.
- The button that opens the table of QSOs is called "QSO table"; it had the same name as the choice of the log.
- Plugins are loaded only from the data folder of the program. Scripts left elsewhere are named in the plugin manager.

### Fixed

- A `PTT ON` that the radio did not confirm is followed by `PTT OFF` at once, from every place that can
  transmit. Before, the radio could transmit until the time limit. When `PTT ON` was not sent at all, no
  `PTT OFF` follows, so a transmission from the microphone goes on, and the program says why.
- After a connection lost during a transmission the program asks the radio: a radio that receives ends the
  transmission in the program, any other answer sends `PTT OFF`.
- CW has the same protections as PTT. The transmit time limit covers it, and texts sent without a break count
  together. A text longer than the limit gives a warning before it is sent, and a text longer than 15 minutes
  is refused. CW is refused when the connection is lost or the radio already transmits.
- While one radio sends a CW text, the other radio stays blocked until the end of the whole text, also of the
  texts added later. A text that may have reached the radio in spite of an error is stopped. A stop that the
  radio did not take is repeated.
- Linux: another program on the same computer can no longer cut the program off from the screen reader and the
  system password store, or use up its memory, with one D-Bus message (`zbus 5.19.3`, `zvariant 5.15.2`:
  `RUSTSEC-2026-0724`, `RUSTSEC-2026-0740`, `RUSTSEC-2026-0741`, `RUSTSEC-2026-0752`).
- A local CW keyer (WinKeyer, DTR/RTS, Hamlib) keeps the other radio blocked until it has finished, also when a
  CW text sent over CAT to the same radio is stopped or ends earlier. The end of the keyer does not unblock the
  other radio while the radio still sends a text from CAT.
- The Hamlib CW keyer sends through the radio of the station, not through the address saved last in the old
  settings. No answer from `rigctld` is an error, not a success.
- A CAT proxy client that disconnects before the radio answers its CW text no longer leaves the radio sending.
- The program takes only a documented answer of the radio as proof of transmitting or receiving. An echo of its
  own command on the cable, an `RX` frame that the manual of the model does not describe and a late or
  unreadable TCI message no longer end the wait for `PTT OFF`.
- **The program shows and logs only what the radio reported.** After connecting, Yaesu, Kenwood and Elecraft
  radios are asked for frequency, mode, VFO and split, also with automatic notifications on. A value that the
  radio did not give is unknown: before, the form, QSOs, REST and the CAT proxy could get `CW`, simplex, `0 W`
  or `S1` that nobody had read. The proxy answers `RPRT -11` for an unknown value; the REST answers keep their
  shape, with an empty mode or `0`.
- A frequency, mode, split or power is changed in the program only after the radio confirmed it. A refusal or an
  old value in the answer is shown to the operator with the reason, and the program keeps the state read from the
  radio.
- A radio that stops answering is shown as a problem with the connection instead of "connected" with old
  values. A single refused meter reading does not count.
- A cut frequency frame of an Icom, a negative or impossible value from FLRig and an error answer in the Hamlib
  connection test are no longer accepted.
- Radio names of modes such as `CW-U`, `RTTY-L`, `DATA-U`, `FM-N` or `DIGU` go to the form, QSOs and ADIF as ADIF
  modes. The name from the radio stays in the radio panel. Existing QSOs are not changed.
- **VFO B and split.** The program tunes, shows and logs the VFO on which the radio receives; the other VFO is the
  transmit frequency only in split. On the FTDX101 split could be switched on instead of off, a selection of
  the VFO ended split on Elecraft radios, and TCI and FLRig showed VFO B although the radio stayed on VFO A.
- The "⇄ A/B" button changes its label only after the answer of the radio. A radio that cannot receive on the
  other VFO by a command, but can exchange them, says so. Without either command the button is disabled.
- Split is switched on only after the transmit VFO has the right frequency and mode, so a call on the old
  frequency or in the old mode is not possible while the radio is being tuned to a spot with "UP 2". When a
  step fails, split stays off and the program says what to check.
- FLRig: a frequency or mode that FLRig had set is no longer shown as an error, a mode that the radio does not
  have is refused, and "radio offline" in FLRig is an error instead of silence.
- A Yaesu radio that refuses automatic notifications (`AI1`) is read in full. Before, the program stopped
  asking it for frequency, mode and split.
- **FlexRadio:** split uses a second slice of this program for transmitting and leaves the receive slice in
  place. Without a second slice it is refused with an explanation, and slices of other programs are not changed.
  Before, split moved the only slice, so reception moved too.
- FlexRadio: an unreadable, too long or incomplete line no longer stops the reading of the next ones, a slice
  without a frequency is unknown instead of `14.000 MHz USB`, a mode change does not reset the filter, an idle
  radio is not shown as disconnected, and the model read from the radio decides whether it can transmit.
- **CAT sharing:** every connected program gets the state of the radio it is connected to, also after the
  operator changes the active radio. There is a limit of 16 programs, and abandoned connections are closed; a
  quiet WSJT-X stays connected.
- **Rotator:** the panel and the map show the direction only when the rotator has reported it. Before, they
  showed `275°` or `0°` at the start and the target of the turn as the position.
- The filter buttons show a filter only after the radio took it. Icom radios get the number of the filter. A radio
  that the program cannot set has the buttons disabled.
- An unknown frequency is shown as unknown on the status bar and in Mini HUD, not as `14.025 MHz`.
- The VFO panel shows an empty signal bar and "—" for a signal or a power that the radio did not report. Before, the
  bar showed a weak signal, and the power was `0 W` or the power from the station settings. Elecraft K4 radios show the
  signal in S units.
- Connecting to the radio at the start stays on after a session without the radio.
- **CAT settings:** the test result is shown only for the radio that was tested; removing a radio asks first and
  says when its password is lost; saving while the window is drawn keeps all radios; closing the window does not
  store settings that "Save" refused; two Hamlib radios have their own model names and connection types; a port
  number can be cleared and typed again. "Detected radio capabilities" say "yes" or "no" and are readable in all themes.
- Errors and events in the CAT diagnostics have a length limit.
- "Stop transmitting" also stops JS8Call. An older JS8Call does not know the command, so the program says
  that it must be stopped by hand. A stop without an answer is never shown as done.
- One answer to "is the station transmitting" is used for profiles, spot alerts and the next transmission:
  the radios, CW, the voice keyer, WSJT-X, JTDX and JS8Call. `PTT ON`, CW, a voice message and a command for
  another program are refused while a digital program transmits.
- A short status from WSJT-X that does not say whether it transmits means "unknown", not "stopped".
- The question about contacts from FLDigi and the question before the first upload block `PTT ON` and the
  shortcuts of the form. Windows kept open during contacts (spot alerts, calendar, antenna comparison, data
  sources and similar) block them only from the keyboard and only while such a window is in use. `Ctrl+F7`
  stops transmitting with any window open, and `Esc` closes the window on top.
- `PTT OFF` goes to the radio before all other commands. It no longer waits for a reading of the radio, for
  another command or for reconnecting, and it cancels every earlier `PTT ON` that has not been sent.
- `PTT OFF` from the window and from `Ctrl+F7` goes to the radio that transmits, not to the active tab.
- A REST or proxy client that disconnects in the middle of a request no longer leaves the radio
  transmitting or the transmit block in place.
- The transmit time limit repeats `PTT OFF` until the radio confirms receive and works also when the radio
  stops answering.
- Icom CI-V: a late `FB`, `FA` or PTT answer is no longer taken for the answer to the next command.
- Hamlib proxy: `RFPOWER` that is not a number from 0 to 1 is refused. Before, `50` meant full power.
- A failed connection to a radio no longer counts as connected at the next attempt.
- The login and password of a Kenwood network radio are removed from every error message and log entry.
- `Page Up` after `Page Down` in the log table returns to the same row at every window height.
- The mode chosen in the entry form (for example `FT8`) is no longer replaced by the data mode of the radio
  when the radio is read.
- A list of POTA parks, a five-digit park number and a park with a location (`US-4578@US-WY`) no longer give
  a false format warning, and the location does not make a second park in the awards.
- LoTW: confirmations could be missed when another program had downloaded them before, because the query had
  no date. A cut report is no longer taken as complete.
- A QSO without its own station callsign was sent without any. It now goes with the callsign of its log
  (not to LoTW, where TQSL uses the station location).
- QRZ and Wavelog: a QSO that was already there was reported as refused.
- Club Log, QRZ, HamQTH, HRDLog and Cloudlog: every "Send all" sent the whole log again, because the result was not
  kept with the QSO.
- A QSO corrected or deleted while waiting to be sent went out in its old form.
- A damaged file of the upload queue was replaced with an empty one without a word.
- When a service sent a password back in the form used in addresses, the password could be left in the
  description of the error. It is now removed in every form, for every service.
- SOTA CSV: a comma or a new line in the notes added a column or a row. A callsign or a summit with
  such a character is now an error that names the QSO.
- Signs in some buttons were shown as empty boxes on Fedora.
- WSJT-X / JTDX: Enter held on a focused "Reply" button sent a command with every repeat of the
  keyboard. Now it sends one.
- JS8Call: a QSO is saved with the reports, the start and end time, the operator and the station that
  JS8Call sent. Before, both reports were always `+0` and the time was the moment of receipt. A missing
  report stays empty. QSOs already in the log are not changed (see `docs/KNOWN_ISSUES.md`, V160-L18).
- JS8Call: the frequency shown is the dial frequency, without the audio offset. The program asks
  JS8Call for the callsign, the locator, the frequency and the version, and the settings tab shows them
  and says what to do when there is no connection, also when JS8Call already has its only connection
  in use.
- JS8Call: a wrong computer name is now an error. Before, the program silently connected to JS8Call on
  the same computer.
- JS8Call: a message from JS8Call no longer changes the mode of the entry. The form follows JS8Call only
  when it changes its frequency, never while a QSO is being typed, and a reading from the radio goes
  first.
- WSJT-X / JTDX: a click on "Reply" could answer another station. When a new decode arrived between
  pressing and releasing the button, the program sent the reply to the station that had just moved
  under the pointer. The button now belongs to the decode, and the list stands still while you point
  at it.
- WSJT-X / JTDX: two running programs no longer change the band, the mode and the frequency of the
  entry in turns. The form follows a program only when that program changes its band, mode or
  frequency, never while you type a callsign, and a real reading from the radio goes first.
- WSJT-X / JTDX: after "Reply" the window says what the program really did: accepted, transmitting,
  station set but not transmitting, or no reaction, and what to check in its settings. Before, it said
  "sent" even when WSJT-X ignored the command.
- World map: without the locator of the station the map drew the station, the path, the beam and the
  day or night from a made-up place. Now it shows none of them and leads to the station settings.
- World map: the antenna beam is drawn along the surface of the Earth, like the path. Before, it was
  drawn by its angle on the screen, which a flat map does not keep (for Poland and 40° it was more than
  30° off).
- World map: a click on the compass turned the antenna and also tuned the radio to a spot under the
  compass. Now it only turns the antenna.
- A callsign of an unknown country no longer keeps the country, the distance and the award status of
  the station typed before it.
- Data of the other station in the entry form: an answer from an online callbook or the local
  callbook no longer replaces what the operator typed. The program fills an empty field and
  refreshes only its own value for the same callsign; a field that the operator cleared stays empty.
- The photo window never shows the photo of the previous station.
- "Worked before" in the entry form, the REST API (`is_dupe`, `is_worked_b4`) and the award marks use
  one name of the mode, so a QSO saved as `USB`, `CW-U` or `PSK` with a submode matches `SSB`, `CW` or
  `PSK31`. `CW-U`, `CW-L`, `FM-N` and `AM-N` no longer count as digital modes.
- Plugins: a callsign set with `set_qso_field` works like a typed one: the data of the previous station
  are removed and the country, the suggestions and the lookup follow the new callsign.
- ADIF import and LAN Sync: a confirmation written as `V` (Verified) or in lowercase is stored
  as `Y`, so it counts for the awards, filters and statistics. QSOs already in the log are not
  changed (see `docs/KNOWN_ISSUES.md`, V160-L1).
- `DXCC = 0` (no entity, for example `/MM`) is no longer counted as a worked DXCC entity and
  never gives a "new entity" mark.
- Band map: the `QSY` button of a station sets the mode and the split like a click in the cluster
  list, with the same settings. Before, only the frequency changed: the split of the previous
  station stayed on and the QSO could be logged with the wrong mode.
- WSJT-X with a dial frequency outside the amateur bands no longer marks a worked entity as a new
  band.
- "Worked" marks and the `DUPE!` warning know the same mode under its other names: a QSO saved with
  the mode of the radio (`USB`, `LSB`, `CW-R`) or imported as `PSK` / `MFSK` with a submode now matches
  a station spotted in SSB, CW, PSK31 or JS8. QSOs in the log are not changed.
- The mode of a spot: a mode written in the comment goes before the guess from the frequency, so an
  FT4, JS8 or CW station on an FT8 frequency is not shown and logged as FT8. `RTT` and `PSK125` are
  recognised.
- Split from a spot comment: `UP` or `DOWN` that would leave the band of the station does not set the
  split, and a report after a comma (`UP, 59`) is not an offset.
- A person who writes the speed (`WPM`, `BPS`) in the comment is no longer taken for a skimmer.
- The contest window marks an FM QSO after an SSB QSO with the same station on the same band as a
  duplicate in the IARU HF Championship, like the score.
- A click on a spot on the world map or in the contest window replaces the POTA/SOTA references
  of the previous station. Before, they stayed in the form.
- POTA/SOTA references taken from a spot disappear when a different callsign is typed. References typed
  by hand stay.
- An edit of a QSO no longer removes a confirmation or an upload mark that arrived during the edit.
- The `FT8` and `FT4` buttons of the VFO panel set the data mode of the radio, like the command `FT8`.
- After a change or a reload of the log and a restored backup, the filter mark, the deletion question,
  the list of duplicates and the award details of the previous log are cleared.
- The award status and the propagation of the typed station follow a change of the band and the mode.
- Wiping the callsign in the contest window also clears the country and the data of the station.
- The spot list lost the mark of a row from the `sh/dx` history of the node, so such a row looked like a
  live report. Now it keeps the mark until somebody reports the station again.
- An upload result reaches its QSO also when the logbook was deleted or the program closed in the meantime,
  so the QSO is not sent twice. A corrected QSO goes to the upload queue at once.
- CAT settings: "Save" and "Close" are always visible, also on a small screen and without Hamlib. Removing the
  last radio closed the program, and the choice of a radio could point at a removed one.
- Editing a QSO on a small screen or with larger text: "Save" and "Cancel" are always visible. Voice keyer:
  "Stop loop" and "Save settings" no longer hide below a long list of messages.
- A Kenwood radio that closed the network connection stayed "Ready".
- LAN Sync: QSOs sent after a break keep their additional fields, only the missing QSOs are read, and the
  other station learns at once that this one has stopped.
- REST API: an ADIF export in pages keeps the additional fields, and `offset` works with a filter.
- REST API: every `Origin` header must be allowed, and the word `Bearer` may be written in any case.
- Updater: a lock left by a crashed update is removed safely, the checksum is counted without loading the
  file into memory, and when a file cannot be restored the backup folder stays and its place is shown.
- Mini HUD: the cursor is in the callsign field at every entry, not only at the first one.
- A recording of a QSO is kept when the program refuses the QSO, and goes to the corrected one.
- A recording that cannot be played gives a message, and so does a log list that cannot be read, with "Try
  again".
- Contest window: the frame of a duplicate no longer surrounds the other fields.
- The list of plugins is not downloaded again and again after an error.
- `Enter` in the VFO and CW terminal fields does nothing behind an open question window.
- VFO: a step down from a frequency below 100 kHz no longer raises it to 100 kHz, and the display shows all
  digits up to 300 GHz.
- Wake-on-LAN works with an IPv6 address.
- Texts are no longer cut off or shortened with "…" in any language, also on small screens and with larger
  text: names of the columns in the log, hints in the fields, window titles, the toolbar of the panorama, the
  band plan and theme windows and the lists in "What I can still confirm".
- Manual: the title of the chosen chapter is visible in the list of chapters.
- Status bar: one colon after the word "Log" instead of two.
- First run wizard and the language menu: languages have their own names. The flags looked like two loose
  letters on most systems. Awards and the QSO form have a pin or a medal instead of a flag.
- The own callsign is called "station callsign" in the wizard, the station and log profiles and the cluster login.
  In Polish and Russian it was called the callsign of the other station.
- First run wizard: the field with the country is called "DXCC entity", not "DXCC number".
- Manual: the group for the serial port is `dialout` on Fedora and openSUSE, and `uucp` on Arch.
- Host and port labels of CAT, the rotator, the cluster, N1MM, FLDigi and JS8Call are translated.
- The first log, named by the program, is shown in the language of the program. A name typed by the operator
  is never changed, and the log database, exports and services keep the name they had.
- Czech and Slovak: one word for the log, "deník" and "denník".
- No QSO is lost: a restore stops new writes before the safety copy, a large deletion and its undo are one
  transaction, and two windows or two programs never share one undo step.
- An ADIF import no longer invents a report, shows an unreadable or too large file as an error, can be stopped in
  every phase, and checks duplicates again when it saves.
- A QSO from WSJT-X, JS8Call, FLDigi, REST or LAN gets the saved station callsign, not one that is still being typed.
  Two packets about one contact are one QSO.
- Filters, statistics, duplicates and awards ignore the case of a band and a mode. An end date of a year or a month
  covers the whole period.
- Services: a whole log sent to Club Log as a file is marked as sent only when the service counted every QSO; one bad
  QSO no longer stops a batch for eQSL; an error page is not an empty log; cut lists are reported.
- A QSO deleted or corrected here no longer comes back from another Multi-Op station. Two large logs no longer block
  each other.
- REST API: a QSO without `journal_id` goes to the active log, an unknown log gives an error 4xx, and an unsure
  transmitter is not reported as receiving.
- One bad value in the settings goes back to its default. Before, the whole file was rejected.
- An update interrupted by a crash or a power loss leaves one complete version of the program (Linux: the next start
  finishes or rolls back; Windows: the helper restores the old files). This works for updates from `1.6.0` on.
- DX cluster: the callsign goes to the node once for each connection, and "spot sent" appears after it was sent. POTA
  spots keep their age.
- Satellites, astronomy and the map without your locator ask for it. Before, they showed a made-up position.
- A QSO recording interrupted by a crash comes back at the next start (Linux), and a recording that stopped by itself is
  not reported as a success. The spectrum scale is in dBFS.
- "Cancel" in the first-run wizard brings everything back. The station profile is saved with all its data. Mini HUD has
  every band and mode.
- The manual describes what the program does: satellites, awards, contests, plugins, Multi-Op and the setup of the system
  were corrected in all ten languages. Texts no longer promise a built-in database of managers or its size.
- Installation packages: a beta or release candidate can be built, the MSI can be built in a folder with a space in its
  name, and the Flatpak builder refuses files that are not in the commit.
- The end of a CW text belongs to that text. A late end of an earlier text no longer unblocks the other radio while
  the next text is being sent, and a faster or slower CW speed does not move the end.
- "Stopped" is shown only after the keyer, WSJT-X or JS8Call confirms it. Closing the program ends the voice
  keyer, CW and PTT first and only then waits for an import or a restore.
- A reply to WSJT-X is refused while another copy of WSJT-X or another radio transmits.
- **A radio that does not say which VFO it receives on is shown as unknown**, without the frequency of VFO A, and a
  command that depends on the VFO is refused with the reason. Tuning without split still works.
- Split: when the radio refuses a mode, the transmit VFO goes back to the old one; when that fails, split is off and the
  program says so. FLRig split is refused when FLRig does not tell the VFO in use.
- Programs connected through the CAT sharing port all see the same state of the radio. An unknown transmit
  frequency gives `RPRT -11`, not the receive frequency.
- Linux: `rigctld` started by the program ends with it, also after a crash, so the radio port is free again.
- **A log opened by two programs.** Restoring a backup and going back to an older database are refused while
  another SPLogbook has the log open, also between Flatpak and another package. When the file of the log was replaced by
  an older version, the program says so, takes no more QSOs into the old file and writes the waiting ones to the new one.
- An undone removal of a QSO puts it back into the upload queue. A restored older version of a QSO keeps the DCL
  confirmation.
- During a large undo the program does not close or restore a backup without a word, and the next "Undo" takes the
  newest change.
- QSOs from other computers: a program on another computer no longer hides the same QSO of the local one, and the question
  appears also when that program has just disconnected. Closing the program with such QSOs waiting asks first.
- **Multi-Op:** a QSO deleted here does not come back because of a different clock of the other station; in doubt the
  operator decides. An undone removal goes to the other stations too. Much work from one station does not break
  the connection, and a station with `1.5.0` gets QSOs only when its log is known.
- "Add an ADIF field" leaves the other typed values alone. The name of a programme and its number change together or not
  at all, and `MY_SIG` with `MY_SIG_INFO` go to the export.
- CSV export is made from one state of the log, also while QSOs are being written.
- CQ Marathon: the six countries outside DXCC have their own list of QSOs. DOK and RDA: the filter and the counter use one rule.
- "Check the log" finds QSOs made with a `/MM` or `/AM` station that the program itself gave a country, and corrects them
  after a question. The correction can be undone.
- A contest removed from the list is the one that was chosen, also with two of the same name. "Available now" counts
  different multipliers, not stations. For an unknown contest the sent exchange is empty instead of `#`.
- SOTA CSV: the example summit is no longer written to the file.
- Club Log: when the result of a file is not known, its QSOs wait with the reason and are not sent again by themselves.
- DX cluster: the callsign and the password are sent when the node asks for them, also to slow nodes.
- **Settings:** one unreadable value changes only itself. Unreadable switches stay off, and an unreadable link to the
  password store asks the operator instead of starting without the passwords. The copy of a damaged file has no passwords.
- The first-run wizard changes nothing before "Save".
- Linux: a recording interrupted by a crash comes back also after a quick restart, and a new recording never replaces an old
  one.
- Removing an entry of a list, and closing a window with unsaved changes of the club lists, asks first everywhere in the
  same way.
- **Windows update:** the files are taken from the same opened file that was checked, a start of the program does not
  disturb an update in progress, and a result of another attempt is not taken for this one. The PowerShell way keeps the
  same journal of changes as the helper.

### Security

- Archives and installers are checked again right before they are used. A release that needs a newer updater is refused
  before the download. A new signing key file is private and never replaces an existing one.
- Crash reports and the error stream contain no passwords, tokens or private paths.
- Photos are downloaded only over `https` from a public address, with limits of size and dimensions.

---

## [1.5.0] - 2026-12-23

Minor release, built for logs of up to 500 000 QSOs. Published by CI only when the tag
`v1.5.0` is pushed, with the same assets as 1.4.1: the portable Linux `tar.gz`, the AppImage,
the DEB (Ubuntu 26.04 LTS), the RPM (Fedora 45, openSUSE Tumbleweed), the Flatpak bundle, the
Windows `zip`, the Inno Setup installer and the MSI, together with `SHA256SUMS.txt` and the
signed release manifest. The settings format is unchanged; the database is migrated to schema
12. The portable archives and the Windows installers can update themselves from 1.4.1.

### Upgrading from 1.4.1 — migration note

- **Automatic database migration 11 → 12** on the first start of 1.5.0. Before it, the program
  writes a verified copy of the log to `backups/pre-migration/` (a failed copy stops the
  migration and leaves the file untouched) and checks the free space: at least twice the size
  of the database with its `-wal` file. With too little space the log is not changed. The
  migration runs before the main window opens: on a log of about 500 000 QSOs the first start
  takes about 30 seconds without a window (a migration progress window is planned after
  1.5.0). Later starts are not affected.
- **Return to the previous version (D-10)** — **Help → Check for updates → "Return to the
  previous version…"** restores the log from the pre-migration copy for 1.4.1 and exports the
  QSOs added or changed after the update to ADIF files (one per journal, under
  `backups/schema-rollback/`) for import into 1.4.1. QSOs deleted after the update come back
  with the copy. Portable archives and the AppImage swap the log themselves; installer and
  package installations (MSI, Inno Setup, DEB, RPM, Flatpak) get a prepared log and step-by-step
  instructions, and the active log stays untouched. Version 1.4.1 refuses a schema 12 log, so
  restore it before starting the old version.
- **Radios without a PTT state read-back** — for example Hamlib answering `RPRT -11` to the
  PTT query, or a TS-890S/TS-990S that does not answer `RX;`. To keep the transmitter safe,
  after `PTT OFF` without a confirmed RX read-back the TX arbiter stays in the `Unknown` state
  (fail-closed) until the CAT connection is restarted, instead of releasing the lock on an
  assumed RX; until then a new `PTT ON` is refused. Reconnect CAT to transmit again.

### Added

- **Award views** — DXCC Challenge, 5BDXCC, 5BWAZ, CQ DX Marathon and an entity × band × mode
  matrix, with a sponsor switch (paper, LoTW, eQSL, ARRL/CQ, any) and a per-sponsor breakdown
  of confirmations; clicking a cell lists the matching QSOs.
- **Multi-band panorama** — up to 4 band map strips at once, each following the radio (Auto)
  or pinned to a band, with zoom and pan; a strip can be detached into its own window. A shared
  spot index keeps several strips cheap.
- **Cabrillo transmitter ID** — the `t` column (WWROF) for Multi-Two and CQ WW Multi-Single,
  WPX serials per transmitter, `CATEGORY-TRANSMITTER` in the contest settings and exchange
  columns as wide as their content.
- **REST API v1** — keyset paging (`?cursor=` with the `X-Next-Cursor` response header) and
  full-text search on the FTS5 index.
- **Screen readers (D-07)** — AccessKit names for the QSO form, Mini HUD, dialogs and the main
  views, and live announcements for notifications and the DUPE warning.
- **CAT diagnostics window (D-17/D-18)** — records CAT frames per radio while enabled (off by
  default, not saved), with secrets, locators and public addresses redacted; the report can be
  copied or saved.

### Changed

- **Foundation for 500 000 QSOs** — one SQLite writer thread with a read-only connection pool
  (`DbHandle`); migration 12 adds a UTC sort key (`chrono_utc`), an FTS5 trigram index, award
  counters per journal (`agg_journal_slot`), `qso_history` and `tx_id`; the log view runs on an
  in-memory index with an LRU page cache and the main window opens before the log is loaded;
  QSO changes travel as deltas and the awards are computed from counters; ADI, ADX, CSV and
  filtered exports are streamed. The old in-memory log view (`legacy`) is removed. All 19
  performance budgets (D-13) are met on 200 000 and 500 000 QSO logs.
- **Stricter local REST API checks** — every request needs exactly one `Host` header naming a
  local address (`127.0.0.1`, `localhost` or `[::1]`); without an API key the `Origin` and
  `Sec-Fetch-Site` rules cover every method, WebSocket and the public paths (clients that send
  neither header keep working); the key is trimmed and a blank key is replaced with a generated
  one.
- **Plugins and Marketplace** — catalogue and scripts come only from the official
  `sp6ina/SPLogbook` repository, with size limits on downloaded catalogues and scripts.

### Fixed

- A QSO without a known frequency is saved without one instead of with an invented
  `14.025 MHz`; the radio frequency is used only within the band selected in the form. QSOs
  saved earlier with that default are not changed.
- Data filled in for one callsign is cleared when the callsign changes (fields edited by the
  operator stay), and switching journals keeps the station data of each journal.
- One mouse-wheel notch over the VFO is exactly one tuning step.
- The DX Cluster spot table fills the panel height, and the band map clips its stacked labels
  to the plot and shows a `+N` marker for labels that do not fit.
- `PTT OFF` is delivered before `rigctld` is stopped, and replies are no longer shifted after a
  timeout.
- CAT/PTT robustness for Hamlib, FLRig, TCI, FlexRadio, Kenwood and Icom: `PTT OFF` survives
  timeouts and cancellation, a rejected `PTT OFF` is not treated as a release, no RX state is
  invented, and focus loss, the command palette and shortcuts behind dialogs no longer reach
  PTT or the contest `Enter`.
- LAN Sync stops cleanly, the host proves the shared key before a peer reports Connected, and
  catch-up no longer drops data; the protocol stays compatible with 1.4.1.
- The audio recorder uses safe temporary files and stops recording and playback on exit.

### Security

- LAN Sync: limits on connections, pending handshakes and handshake time per address, and a
  bounded catch-up.
- Plugins and Marketplace: official sources only and bounded downloads.
- Callbook photos are stored, shown and opened only from `https://` addresses of public hosts;
  Cloudlog/Wavelog sends the API key over plain HTTP only to hosts on the local network.
- REST API v1: stricter local request checks (see Changed).
- The self-update fallback reports a failed rollback as needing manual recovery instead of
  restarting the program.
- Five yanked crates replaced (`async-executor`, `pin-project-lite`, `serde`, `serde_core`,
  `serde_derive`); `cargo audit` runs with `--deny warnings` and exactly five documented
  exceptions.

---

## [1.4.1] - 2026-12-08

Patch release of the 1.4 line. Published by CI only when the tag `v1.4.1` is pushed, with the
same assets as 1.4.0: the portable Linux `tar.gz`, the AppImage, the DEB (Ubuntu 26.04 LTS),
the RPM (Fedora 45, openSUSE Tumbleweed), the Flatpak bundle, the Windows `zip`, the Inno
Setup installer and the MSI, together with `SHA256SUMS.txt` and the signed release manifest.
The database schema and the settings format are unchanged; the portable archives can update
themselves from 1.4.0.

### Linux packages — migration note (D-26)

- **Hamlib is no longer bundled** in the portable `tar.gz`, the DEB, the RPM and the
  AppImage: no `lib/` directory, no `libhamlib`, no `rigctld`/`rotctld` and no Hamlib
  licence text. The Windows ZIP keeps its bundled Hamlib; the Flatpak is unchanged (it
  connects to a daemon over TCP).
- **Who needs to act:** only users of a Hamlib rig or rotator through `rigctld`/`rotctld`.
  Install the daemons from the distribution — `libhamlib-utils` on Debian/Ubuntu, `hamlib`
  on Fedora, openSUSE and Arch — or connect over TCP to a daemon running elsewhere. Native
  CAT (Icom, Kenwood, Yaesu, Elecraft, FlexRadio), TCI and FLRig need nothing.
- The packages only suggest Hamlib: DEB `Suggests: libhamlib-utils`, RPM `Suggests: hamlib`;
  it is never a hard dependency. The RPM licence is now `GPL-3.0-or-later` (no LGPL Hamlib
  component is redistributed).
- The DEB and RPM no longer depend on `libusb-1.0`: neither `SPLogbook` nor
  `splogbook-updater` links it, and it was only needed by the formerly bundled Hamlib.
- DEB and RPM upgrades remove the old Hamlib files. Updating a portable `tar.gz` from 1.4.0
  leaves the old `lib/libhamlib.so*`, `rigctld` and `rotctld` in the program folder; they are
  unused and can be deleted by hand.
- `rigctld`/`rotctld` (and a Flatpak sandbox) are detected in the background and cached; the
  CAT and rotator panels show a non-blocking installation hint when a daemon is missing. On
  Linux the Hamlib source reads "Automatic (program folder, then PATH)"; on Windows it still
  reads "Bundled". The saved setting is unchanged.

### Added

- **Local crash reports (D-36)** — a crash writes `crash_*.log` to `<data>/crashes` (never
  next to the program) with the build identity, UTC time, thread, location and a stack trace
  with addresses; the home path, the user name, secrets (passwords, tokens, API keys,
  `Authorization` headers, quoted JSON values) and location data (locator, coordinates, QTH)
  are redacted, and the newest 20 reports are kept. A session that ends without a clean exit
  and without a crash report produces `unclean_*.log` at the next start. A non-blocking bar
  offers the reports at start-up with a preview, export of a copy and "mark as read". Nothing
  is sent over the network. `scripts/symbolize_crash_report.py` symbolizes a report offline
  against the debug symbols that CI keeps as unpublished artifacts (`.debug` on Linux, PDB
  and linker MAP on Windows); frames outside the program are shown as `<external>`.
- **Standalone key mode for CW (D-02)** — a new setting, off by default, that can only be
  enabled after confirming a modal warning; while it is on, a ⚠ indicator stays visible in
  the CW terminal.

### Changed

- **Faster without changing the data model** — editing a QSO rebuilds the awards once from
  the loaded view instead of re-reading the journal (about 4–5 times faster on 200 000 and
  500 000 QSO logs); the start-up SCP list comes from the active journal without `UPPER`;
  derived state is rebuilt per journal; the log filter cache allocates nothing per frame and
  narrows the previous result when the query grows; the selection is a `HashSet`; the
  shortcut registry is built once; plugin and CAT state is copied only when it changes; toast
  notifications repaint by their expiry time.
- **Rhai plugin hooks run on their own worker thread** (`splog-plugins`) instead of the
  interface thread: a queue of 256 events that drops the oldest event when full (counted and
  logged at most every 10 s); enabling, disabling and reloading go through the same ordered
  queue and are never dropped; each event carries the state from the moment it happened; the
  50 ms time budget and the query limit also apply to `eval()`, and an `eval()` that timed
  out is cancelled; the worker is stopped and joined on exit.
- **CW needs a connected radio (D-02)** — without a CAT session in the `Ready` state, CW is
  blocked for every keyer type (WinKeyer, DTR/RTS line, `rigctld`, the radio's own CW
  encoder) unless the standalone key mode is on; a degraded or reconnecting session counts as
  not connected, and the TX arbiter lease is taken only for a connected radio.
- **Bounded CW queue with an absolute `Abort`** — the keyer accepts up to 32 texts and 1024
  characters and rejects more without blocking; `Abort` bypasses the queue and stops keying at
  once even when the queue is full, including the TCI and FlexRadio SmartSDR CWX keyers.
- **Build and release hygiene** — architecture guards in the normal test run: a ratchet on
  `.lock()` calls in the GUI, an exact list of module-boundary exceptions (D-29) and no new C
  dependency (D-35: only SQLite and AWS-LC compile C; packages bundle no shared libraries
  except the closed Hamlib set of the Windows ZIP). AWS-LC is always compiled from the pinned
  sources (`AWS_LC_SYS_USE_SYSTEM=0`) in CI and in the Flatpak build. The Windows ZIP is
  checked against a closed file list.

### Fixed

- JS8Call — the listener thread is managed: it is stopped and joined when the integration is
  turned off, restarted, and on exit; a host name is resolved off the listener so stopping
  never waits for DNS; the connection is closed at once on stop and on every exit; a message
  split by a read timeout is no longer lost.
- Mini HUD — the callsign field gets the focus when the compact mode starts and after a save;
  `Enter` saves and `Esc` clears, but not while a dialog or a suggestion list is open; an open
  contest window no longer blocks the keys in the Mini HUD.
- `Enter` in the main QSO form saves even when the contest window is open in another tab or
  split, as long as the focus is in the main form.
- Contest window — the callsign is upper-cased while typing and SCP suggestions come from the
  SCP engine, computed when the field changes; `Ctrl+R` switches Run ↔ S&P (not while a dialog
  is open), changes only the active journal's session and is saved.
- The WWFF and RDA tabs are available under "Other" in the QSO details.
- Editing a QSO: if the saved row cannot be read back, the view shows the saved record instead
  of the old one, and the "QSO updated" event is published after the awards are rebuilt.
- The RPM builder's version self-check compared a prerelease against a fixed `1.4.0` base and
  would have stopped the build of a prerelease of another version; it now uses the base
  version of the build. The ordering `1.10.0 > 1.9.x` is verified in every channel (built-in
  updater and signed manifest, Inno Setup, MSI, DEB, RPM, Flatpak) (D-01).

### Security

- `serde_json` 1.0.157 (RUSTSEC-2026-0649, RUSTSEC-2026-0650).
- AWS-LC never links a system library in CI or Flatpak builds (`AWS_LC_SYS_USE_SYSTEM=0`).
- A plugin's `eval()` can no longer run past the 50 ms hook budget or the query limit.
- Crash reports are local only and redacted before they are written (see Added).

---

## [1.4.0] - 2026-12-02

Stable release. Published by CI only when the tag `v1.4.0` is pushed: the portable Linux
`tar.gz`, the AppImage, the DEB (Ubuntu 26.04 LTS), the RPM (Fedora 45, openSUSE
Tumbleweed), the Flatpak bundle, the Windows `zip`, the Inno Setup installer and the MSI,
together with `SHA256SUMS.txt` and the signed release manifest. Every package is published
only after all of its CI verification jobs have passed (`ADR-72`).

**Upgrading from 1.3.0:** the portable 1.3.0 archives (Windows ZIP and Linux `tar.gz`)
cannot update themselves to 1.4.0. Download the 1.4.0 archive and extract it into a new,
empty folder; the log and the settings are stored outside the program folder
(`%APPDATA%\SPLogbook` on Windows, the XDG data and configuration directories on Linux)
and are kept. Self-update of the portable archives works from 1.4.0 to later 1.4.x
releases.

### Added

- **Flexible workspace** — six modules (contest, WSJT-X decodes, CW macros, statistics,
  awards, equipment) can be docked like any other tile; up to 12 named workspace pages,
  each with its own layout, switched with Ctrl+PgUp/Ctrl+PgDn; a layout lock; layout
  profiles export and import safely together with pages, modules and the toolbar.
- **Band plan editor** — per-band segments with live validation, a multi-band preview,
  JSON import/export and built-in IARU Region 1, 2 and 3 plans (a region selector drives
  both reset buttons, fills bands missing from an imported plan, and persists Region 2 and
  Region 3 presets cleanly). With CAT connected, a needle marks the radio frequency on the
  preview. The plan drives the band map, the mode of cluster spots, filters and the SDR
  panorama. Band edges follow the widest IARU allocation inside the ADIF limits (80 m up to
  4 MHz, 40 m up to 7.3 MHz, 6 m up to 54 MHz, 2 m up to 148 MHz, 70 cm 420–450 MHz), so
  QSOs made in Regions 2 and 3 get their ADIF band.
- **Menus and personalization** — nine menus organized around operating; a customizable
  toolbar (order, visibility, icons-only mode); theme personalization (accent colour with a
  WCAG contrast check, interface density); a customizable status bar (TX/RX and frequency
  always visible).
- **Production GUI PTT ON** — desktop sessions can now key PTT through `Ctrl+Shift+F7` or
  the VFO panel, guarded by the single-TX `TxArbiter`, exact-modifier input gates (text
  focus, IME, modal dialogs, window focus), a 3-minute service-level TX watchdog, and
  emergency PTT OFF. Rhai plugin automation (`PluginAutomation`) stays fail-closed
  (`NotEvaluated`).
- **Native CAT profiles, model selector and protocol extensions:**
  - **CAT Settings profile picker:** dropdown selectors populated from the native profile
    registry alongside custom model entry for Icom, Kenwood, Yaesu, Elecraft, and FlexRadio.
  - **Icom CI-V:** per-model RF power scaling (`10 W` / `50 W` / `100 W` / `200 W`), new
    profiles for `IC-7300MK2` (`0xB6`), `IC-9700` (`0xA2`), `IC-7760` (`0xB2`, 200 W,
    `07 D0`/`07 D1`, `1A 06`), `IC-905` (`0xAC`, 6-byte BCD up to 10 GHz), `IC-R8600`
    (`0x96`, RX-only) and `IC-2730E` (`0x90`), explicit manual CI-V address support
    (including manual `0x94` on other models), `DATA-L`, and `PSK`/`PSK-R`/`DD` modes.
  - **Yaesu ASCII:** profiles for `FTDX101D`/`FTDX101MP` (9-digit `FA`, 200 W `SetPower` on
    `FTDX101MP`), `FTDX3000` and `FT-450D` (8-digit `FA`), `FTX-1` (9-digit `FA`, `ST`
    split), `ST;` split polling/AI, RIT/XIT offset commands, `?;` rejection handling, and
    `TX0;` safety release on PTT timeout.
  - **Kenwood:** RIT/XIT offset commands, `TX1;` for digital modes (`FT4`, `JS8`, `DIGI`,
    `FSK`), 0–70 S-meter scaling on `TS-890S`/`TS-990S`, and `CB0;/CB1;` main/sub selection
    on `TS-990S`.
- **WSJT-X / JTDX, both ways** — configurable UDP port and multicast group (shared with
  other programs), a decodes window with worked-before assessment, Reply to a CQ, and
  callsign highlighting in WSJT-X.
- **Real CW keying** — K1EL WinKeyer (WK1–WK3, with PinConfig `<09>` and PTT Lead/Tail
  `<04>` controls in the CW terminal), DTR/RTS keying with optional PTT, and `send_morse`
  through `rigctld`; F1–F8 user macros; Enter Sends Message (Run and S&P) in the contest
  window.
- **CW from SDR radios without a keyer cable** — the CW terminal can send text with the
  radio's own CW encoder over the active CAT connection: TCI `cw_macros` (SunSDR,
  ExpertSDR, Thetis) and FlexRadio SmartSDR CWX. Speed changes go to the radio, Esc stops
  at once (`cw_macros_stop`, `cwx clear`), and the text passes the TX arbiter: it is refused
  while another radio transmits or the TX state is unknown, while stopping is never blocked.
- **Resume interrupted uploads** — the Upload Queue tab of Online Sync lists upload plans
  that stopped before the end (service, journal, batches sent and remaining, batches to
  check) with "Resume remaining batches" and "Discard plan" (after a confirmation). Resuming
  restores exactly the stored plan and sends only the batches that have not gone out;
  accepted batches are never sent again, and a plan whose remaining QSOs another plan has
  already sent is refused instead of uploading them twice.
- **POTA activator spots (Hunter)** — optional, off by default: activator spots from the
  public POTA API (`api.pota.app/spot/activator`) join the cluster list and the band map
  with their park reference (fixed HTTPS without redirects, configurable interval ≥ 60 s,
  10 s timeout). Clicking a spot fills the other station's POTA reference without altering
  your own Park-to-Park reference. The retired SOTAwatch endpoint is disabled in the UI with
  an always-visible retired notice.
- **Contest sessions and 21 verified presets across 15 families** — score, multipliers,
  rate, dupes and Cabrillo 3.0 cover only the QSOs of the session; sent exchange per
  contest; verified scoring for `SP DX`, `CQ WW CW/SSB`, `CQ WW RTTY`, `CQ WPX CW/SSB`,
  `CQ WPX RTTY`, `CQ 160m CW/SSB`, `IARU HF`, `ARRL DX CW/SSB`, `WAG`, `Ukrainian DX`,
  `King of Spain CW/SSB`, `Helvetia`, `EU HF Championship`, `Marconi Memorial HF CW`, and
  `All Asian DX CW/SSB`, plus WAE multiplier handling (`4U1V`, `GM/S`, `IG9`/`IH9`, `IT9`,
  `JW/B`, `TA1`) and six regional multiplier tables (US, VE, UR, EA, CH, WAG DOK). Ten
  unverified presets in `RULES` (31 presets total) remain explicitly fail-closed with an
  in-app warning banner and no `CLAIMED-SCORE`.
- **Cluster spots** — mode from the comment words or the band plan, split from `UP`/`QSX`
  comments, refreshed re-spots, new-mode and worked badges, optional rotator turn, and spots
  on the SDR panorama over TCI and the FlexRadio SmartSDR API.
- **Unicode PDF export** — logbook and QSL PDF generation embeds `Ubuntu-Light` TrueType
  fonts from the bundled UI font set (with system-font and ASCII fallbacks) so Polish,
  German, French, Spanish, Italian, and Cyrillic characters render natively.
- **CLDR pluralization engine** — CLDR plural category rules (`One`, `Few`, `Many`, `Other`)
  implemented and unit-tested in `src/core/i18n.rs` for all seven interface languages (`pl`,
  `en`, `de`, `fr`, `es`, `it`, `ru`).
- **Plugins** — new hooks (contest QSO, WSJT-X decode, spot badge), read-only functions
  (worked before, DXCC lookup, band plan, language, UTC time, per-plugin memory), page
  switching, per-call time and query limits, and four new bundled plugins.
- **Backups** — periodic database backups (default every 30 minutes, only after a change),
  restore from a backup inside the program, and a checked backup after an unexpected
  shutdown.
- **Reference data on first run** — a warning bar and a wizard step to download or import
  the country files.

### Changed

- Cabrillo export rejects the multi-transmitter categories `TWO` and `UNLIMITED` with
  `UnsupportedContestCategory` (fail-closed): QSO lines carry no per-QSO transmitter ID
  (`0`/`1`), so such a log cannot be written correctly.
- `POST /api/v1/rig` returns `502 Bad Gateway` when a CAT command (frequency, mode, VFO or
  split) fails and leaves the rig state reported by the API unchanged; CAT errors are no
  longer ignored behind a `200` response.
- Heavy PDF/GPX export serialization and post-save upload queue persistence run off the UI
  thread, and Mini HUD window geometry saves are debounced.
- Adjusted `OperatorDark` (`accent_alt`, `vfo_b`) and `Daylight` (`info`) palette tokens to
  meet WCAG AA contrast ratios.
- Added configuration schema versioning (`CURRENT_CONFIG_SCHEMA_VERSION`), 128-bit CSPRNG
  LAN sync secret generation, Unix parent-directory `sync_all()` on credential vault writes,
  explicit `Unknown` disk-space reporting on Unix updater preflight, and an HTTPS allow-list
  for the plugin catalog.
- Derived MSI version dynamically from `Cargo.toml` in `scripts/build_windows_msi.ps1`,
  aligned `cargo-audit 0.22.2` and dynamic `prerelease` flags in release CI, and enabled CI
  checks on `release/*` branches.
- **Complete translations** — the interface, messages, dialogs, domain error headlines,
  bundled plugins and the manual are translated into all seven languages (pl, en, de, fr,
  es, it, ru). The technical detail of domain errors and the PDF export content stay as
  they are.
- **ADIF** — every ADIF field is kept on import and written back on export; likely
  duplicates (same call, band and mode within 2 minutes and 1 kHz) are skipped on import.
- **Performance with large logs** (200 000 QSOs) — saving a QSO with the table refresh
  1655 → 43 ms, program start 3723 → 1402 ms, typing a callsign 91 → 0.3 ms.
- **Propagation** — forecasts use the station's own locator and, when known, the path to
  the other station's locator.
- **Updates of package installs** — DEB, RPM, Flatpak and AppImage installations show how
  to update them instead of offering an in-app installation that their read-only program
  directory cannot accept.
- **Windows portable ZIP layout** — Hamlib is in `hamlib\bin\`; the ZIP also contains the
  update helper `splogbook-updater.exe` and the portable marker `.splogbook-portable`.
- **Inno Setup and MSI updates** — the installer runs detached from the closing program:
  Inno Setup closes it through Restart Manager, MSI shows its progress and asks for
  elevation. Start SPLogbook again when the installer has finished.
- **Dialogs block risky shortcuts** — every dialog and editor (Edit QSO, journal manager,
  settings windows, Online Sync, theme, band plan, reference browsers, …) counts as modal:
  while one is open, keyboard PTT, the contest CW macros and Enter with ESM, and the
  workspace page shortcuts (Ctrl+PgUp/PgDn) do nothing, and Esc closes the dialog. Working
  windows used during a QSO (CW terminal, Voice Keyer, modules, operator assistant, WSPR)
  are not modal.
- **Typing a callsign** — MASTER.SCP corrections look only at calls of a similar length and
  are computed without allocations: with 65 000 calls a query takes under 1 ms even in an
  unoptimised build, where the previous full scan took 105–240 ms. Previous QSOs with the
  station come from the log in memory, so typing never waits for the database.
- **Command palette** — the search field has the keyboard focus as soon as the palette
  opens: type, pick a command with the arrow keys and press Enter.
- **World map** — coastline, graticule, ocean names and the locator grid are reused until
  the map size, zoom, pan, colours or the grid setting change; the position of a cluster
  spot is looked up once, when the spot arrives.
- **Online Sync uploads** — while a service uploads, its button is disabled and shows the
  batch progress and a Cancel button for that upload; a second upload of the same service is
  refused, and cancelling one service no longer affects another.

### Fixed

- PTT OFF is accepted in `requesting`, `releasing` and `unknown` states, is not blocked by a
  focused text field, cancels pending `requesting` claims cleanly, and clears the TX
  watchdog; `shutdown` in `unknown` state attempts a bounded RX release.
- Receive-only profiles (`capabilities.ptt == false`, e.g. `IC-R8600`, `FLEX-6700R`,
  `IC-706MKIIG`) disable the VFO panel `TX ON`/`TX OFF` buttons and are rejected in `RigHub`
  before entering `TxArbiter`, preventing an `Unknown` lock or blocking a second TX rig in
  SO2R.
- A three-minute transmit watchdog in the rig service forces RX even when the GUI is busy
  and moves the arbiter to `unknown`; `disconnect` and `RigHub::remove_rig` follow the same
  fail-safe rule.
- CW text holds a time-bounded TX lease, so another radio cannot key while it plays; a stuck
  key expires instead of blocking the station.
- Rig model lookup is exact across all backends (including Elecraft and FlexRadio) and no
  longer selects a shorter prefix match; CI-V addresses resolve per model without the `0x44`
  fallback, an unknown Icom model requires an explicit address, and the CAT Settings hex
  input buffer edits cleanly without overwriting explicit `0x94` addresses or blocking
  Backspace.
- CAT Settings highlights the active backend tag case-insensitively (`eq_ignore_ascii_case`),
  synchronizes Hamlib Serial settings directly with `HamlibConfig`, and removes the dead
  rotor test placeholder; the VFO panel displays the actual active rig model, renders full
  GHz digits on microwave bands (`>= 1 GHz`, e.g. `1 296.200.000` and `10 368.100.000`),
  shows `—` instead of a placeholder SWR value, removes non-functional DSP/RF toggles, and
  updates rotor azimuth only after `rotctld` confirms the command.
- Rhai plugin `notify(...)` messages are drained into GUI toast notifications; DX cluster
  menu filters (`current band`, `hide FT8`, `hide skimmers`) filter spots in the cluster
  panel; Send Spot reports an error instead of success when disconnected from Telnet; and
  inactive satellite auto-tracking checkboxes are disabled by default with an explanatory
  tooltip.
- Local REST API restarts cleanly when regenerating the API key, surfaces port bind errors
  as GUI toasts, and persists its enabled state; Cloudlog uploads support a configurable
  `station_profile_id` (default `"1"`); the Upload Queue hides the unused empty eQSL row;
  SOTA CSV export always covers the full active journal even when an advanced filter is
  active; and GUI errors in Voice Keyer (including creating the recordings directory),
  Wake-on-LAN (red error status), Journal Manager, Advanced Filter, Audio Recorder, QSL
  Designer, and PSK Reporter are surfaced instead of silently ignored.
- Yaesu `IF` decoding uses the documented 25- and 27-character layouts, reads the mode from
  the correct field and no longer infers PTT or split from it.
- Kenwood LAN login uses the model-specific `##ID` frame, decodes UTF-16LE safely, and no
  longer sends the undocumented `##BY`; `TS-590` keeps `MD` (code 9 is FSK-R, 8 is unused),
  `TS-890S`/`TS-990S` use `OM` modes, `TB` split and model-specific power limits.
- Icom digital modes enable DATA with a two-byte `1A 06` frame only on models that document
  it, the S-meter reaches `0241`, CI-V frames up to 1024 bytes are accepted, and
  `IC-706MKIIG` keeps transmit, RIT, split and power disabled until hardware validation.
- Elecraft verifies RX with `TQX;` on K4/K4D/K4HD (and `TQ;` on K3/K3S/KX2/KX3), sends a 1 s
  `PING;` keep-alive on K4 TCP, limits K3/K4 power to 110 W and uses the `L` power suffix
  only on the K4.
- FlexRadio parses comma-separated `info` fields, maps `PKTUSB`/`PKTLSB` to `DIGU`/`DIGL`,
  discovers radios for automatic connection, reports two panadapters for `FLEX-6300`, clears
  pending PTT flags on disconnect, omits `sub interlock all` from read-only polls, and
  scales `rfpower` accurately.
- **External protocols:**
  - **FLRig 2.0:** `n:*` setters use `call_nil()`, `set_power` sends `<int>`, `get_ptt`
    propagates errors instead of defaulting to RX, and `disconnect` sends PTT OFF.
  - **Hamlib:** decodes PTT values `1`/`2`/`3` as transmitting, sends `T 0` on disconnect;
    the built-in Hamlib TCP proxy supports `M` passband, `b`/`\send_morse`/`\stop_morse`
    and full `\dump_state`; `rotctld` fails closed on EOF.
  - **TCI 2.1:** case-insensitive frame parsing, WPM clamped to `1..=60`, `|SK|` prosigns
    preserved, and `drive` scaling fixed.
  - **K1EL WinKeyer:** added `<09>` PinConfig and `<04>` Lead/Tail commands and corrected
    WK1 vs WK2/WK3 status bit `0x08` handling.
  - **WSJT-X / JS8Call / fldigi / N1MM:** WSJT-X handles empty-callsign Clear packets, Qt
    `QDateTime` timespecs `0..=3`, and caps the peer table at 64 entries; JS8Call rejects
    `<= 0 Hz`; fldigi uses mode-aware default RST (`59`/`599`) and fails closed on `tx()`;
    N1MM enables UDP broadcast.
- Online uploads disable HTTP redirects for all credential-bearing POST requests (LoTW,
  eQSL, Club Log, QRZ.com, HamQTH, HRDLog, Cloudlog), require `RESULT=OK` with `COUNT=1` on
  QRZ, verify `<APP_LoTW_EOF>` on LoTW reports, and fail closed on `InFlight` scheduler
  jobs.
- Restore verifies the WAL checkpoint, uses the SQLite backup API for staging and refuses to
  run while another instance holds the log.
- The updater verifies manifest signatures strictly, replaces Windows files through a synced
  `.new` file and `MoveFileExW`, reads and cleans up the `WindowsPortableZip` helper journal
  on startup, and recovers a stale `.update.lock`.
- The release workflow fails on test errors (`pipefail`), runs clippy and a security audit
  before publishing, pins the Hamlib archive digest and derives the manifest channel from
  the version.
- Band table and IARU region presets include 2190 m, 630 m, 1.25 m, 33 cm, 60 m USB across
  regions, `5B` (Cyprus) prioritized as Region 1 even when `cty.dat` reports continent `AS`,
  and 1800 kHz for 160 m in Regions 2 and 3; WSJT-X listens on loopback unless multicast is
  configured.
- The second SPLogbook instance exits instead of opening the same log; Inno Setup checks the
  real packed MSI upgrade code.
- ADIF export uses canonical `MODE`/`SUBMODE` pairs (including MFSK, DIGITALVOICE and PSK
  families), writes QSL dates only for statuses that allow them, normalizes `QSL_RCVD=V` /
  `LOTW_QSL_RCVD=V` / `EQSL_QSL_RCVD=V`, and preserves `USERDEF` headers.
- Contest GUI exchange validation accepts optional state in `CQ WW RTTY`, state/zone in
  `CQ 160m`, canton/serial in `Helvetia`, province/serial in `King of Spain`, age `00` in
  `All Asian DX`, and 2-digit year in `EU HF Championship`; `ContestCacheKey` tracks
  `my_itu_zone` for live IARU HF rescoring; `CQ WPX Contest (SSB)` is selectable alongside
  `CQ WPX Contest (CW)`.
- Cabrillo export fails on an unknown band, validates contest modes, accepts the
  single-transmitter categories (`ONE`, `LIMITED`, `SWL`), emits the full `CATEGORY-BAND` list, uses 13/6-character
  columns and normalizes phone reports to `59` while keeping `599` for CW/RY/DG.
- HamQTH solar data and the retired SOTAwatch spot endpoint are disabled with explicit
  unavailable/retired feedback in the UI instead of fabricated or empty results.

- The contest rate meter showed zero for QSOs entered in the QSO form.
- The cluster reported SSB spots with "UP" in the comment as CW.
- Invented placeholder values were shown as solar data before any measurement.
- WSJT-X QSOs without reports were stored with an invented "-10" report.
- "Open data directory" on Linux opened the configuration folder instead of the database
  folder.
- Self-update of the Windows portable ZIP and of the Linux portable `tar.gz` failed for the
  official archives. Both now pass the update plan, roll back a failed file replacement,
  release the update lock, remove the downloaded archive and start the updated program.
  SPLogbook now unpacks the Windows ZIP itself instead of calling PowerShell's
  `Expand-Archive`, so the update no longer depends on the PowerShell version or modules
  installed on the computer.
- "Check for updates" reported an error when the installed version was already the latest.
- A second SPLogbook running on the same log was taken for a crash of the previous session.
  The session marker is now held under an operating-system file lock: the second instance
  shows a warning, makes no "unexpected shutdown" backup and leaves the marker of the
  running program alone.
- The LoTW download asked for a report without QSO records and took the LoTW login error
  page for a successful download. It now requests the QSL records, needs HTTP 200 and an
  ADIF header, reports a wrong password as a login error and counts only records marked
  as received.
- The eQSL inbox download always failed: eQSL answers with a page that links to the ADIF
  file. The program now follows that link, only to an `eqsl.cc` address over HTTPS.
- IARU HF Championship scored HQ stations and IARU officials as ITU zones once the prefix
  database had filled in the zone. The received exchange now decides; only 160–10 m
  without WARC and CW/phone count, and the score no longer depends on the order of QSOs.
- Contest exchanges: SP DX Contest rejected voivodeship letters and had no 160 m, ARRL
  International DX rejected states and provinces, ARRL Field Day rejected three-letter
  sections and two-digit classes. In SP DX an SP operator now enters the serial number and
  an operator outside Poland the voivodeship letter.
- Cabrillo 3.0: bands from 50 MHz are written as band designators (`50`, `144`, `432`,
  `1.2G`, …) instead of kHz, FT8/FT4 QSOs accept signed dB reports (`-10`, `+05`), the dupe
  check ignores letter case and treats USB/LSB as SSB, and a contest session belongs to the
  log it was started in.
- ADIF: a POTA reference next to another `SIG` activity (e.g. WWFF) was lost on re-import, a
  paper QSL date was stored as an eQSL date, and a file without a header lost records when a
  field contained `<EOH>`. The filtered ADIF export reported success after a failed write;
  it and the ADX export now also keep fields that have no column of their own.
- A failed HamQTH solar request showed invented values (SFI 135, K 1); it is now an error
  unless the response carries the solar flux or the K index.
- Switching the log or restoring a backup removed the MASTER.SCP calls from Super Check
  Partial until the program was restarted.
- With the advanced filter on, the awards matrix and the world map counted only the
  filtered QSOs.
- A WSJT-X packet with an over-long text field could shift the fields that follow it.
- Locators with sub-square letters beyond X (e.g. `JO81ZZ`) were accepted as 4-character
  locators.
- Custom contest editor: deleting a contest listed above the one being edited made Save stop
  the program (index out of bounds) or overwrite another contest.
- The command palette and the "Add cluster" dialog stayed open after a command, Add or
  Cancel, and a second Add stored the server twice. The palette's PSK Reporter command now
  opens the PSK Reporter tab of Online Sync, and its command buttons no longer get an invalid
  size.
- The Edit QSO window lost the keyboard focus and its position with every character typed
  into the callsign field.
- Ctrl+Shift+S saved the configuration (Ctrl+S) instead of opening the statistics.
- The journal manager, the advanced filter and the QSL label designer kept the log database
  locked while they were drawn and while a file dialog was open, which stalled WSJT-X, the
  REST API and LAN sync.
- Dragging the font scale slider or the backup interval/retention fields wrote
  `station_config.json` in every frame; it is now written once the drag ends or the field
  loses focus.
- With a custom accent colour, selected text could be hard to read: the text colour was fixed
  black or white instead of the contrasting colour computed for the accent.
- Ctrl+K opened the CW macros module instead of the CW terminal, and Ctrl+D/B/M only opened
  their panels; all four now open and close.
- The "new PGA" badge looked at the operator's own PGA instead of the PGA of the station being
  logged.

### Security

- `url` 2.5.9 (RUSTSEC-2026-0592).
- `curve25519-dalek` 5.1.0 (RUSTSEC-2026-0620; only the AVX-512 backend was affected, and the
  SPLogbook builds do not enable it).
- Layout profiles (`.spws`) are size-limited and validated on import.
- Plugin hooks have a 50 ms time budget, a query limit and a bounded per-plugin memory.
- Updates of the RPM/DEB/Flatpak/AppImage installs never unpack an archive into their
  read-only program directory.
- The post-update health check reports only the identity built into the running program; a
  program that the update did not replace can no longer confirm the update.
- A plugin catalogue entry must name a `.rhai` script; before, an entry could write or delete
  any file in the plugins folder, including another plugin's manifest.

## [1.3.0] - 2026-11-20

Stable release. Published by CI only when the tag `v1.3.0` is pushed: the portable Linux
`tar.gz`, the Windows `zip`, the Inno Setup installer and the MSI, together with
`SHA256SUMS.txt` and the signed release manifest. The DEB, RPM, AppImage and Flatpak
packages are built and verified by CI but are not release assets.

### Added

- **User interface overhaul** — shared design tokens (spacing, radii, type scale,
  monospace callsigns/frequencies) and a WCAG-checked palette for the Dark, Daylight and
  High Contrast themes; a typed toast queue (info/success/warning/error with severity
  icons, time-to-live, de-duplication and dismiss); reusable status badges and
  primary/secondary/danger buttons; a status bar with a clear TX/RX indicator; an empty
  logbook state; a sync-in-progress state; a redesigned default dock layout with a minimum
  window size and reliable window geometry restore.
- **Keyboard workflow** — restored Enter (save) / Esc (clear) in the QSO form with a stable
  Tab order, contest-mode save, and spot-click focus on the QSO form.
- **Vector undock/redock controls** — every panel can be popped out into its own window and
  docked back with consistent vector icons (no emoji glyphs).
- **World map** — Natural Earth 110m land vectors (public domain, embedded at build time),
  a smooth single-mesh day/night terminator with a grayline band, vector sun/moon icons, an
  optional Maidenhead field grid, a great-circle path with antimeridian splitting, pan and
  zoom that stay in frame, and responsive 2:1 scaling with letterboxing and scaled
  compass and overlays in docked tiles and floating windows.
- **Audio waterfall** — spectrum plot above the waterfall on a shared frequency axis with
  a dB grid, Peak Hold, five colour palettes, Auto-Level, a crosshair with AF/level/RF
  readout, a passband and target-tone marker, and click-to-QSY (retunes the VFO through the
  existing CAT path; without CAT it only moves the marker). The texture is rebuilt only
  when a new FFT row arrives or a display parameter changes.
- **Reference data** — country files, DXCC entity attributes, regional rules and club
  memberships are loaded from, and managed in, the user data directory with atomic
  installs.

- **Linux portable `tar.gz`** — deterministic single-root archive
  (`SPLogbook-Linux-x86_64.tar.gz`), two-phase safe extraction with entry/size
  bounds, rejection of links and device nodes, and XDG Base Directory data placement.
- **Linux AppImage** — `SPLogbook-Linux-x86_64.AppImage`, built with a pinned official
  `appimagetool` and a pinned type-2 runtime, with verified FUSE mounting and 12 negative
  fixtures.
- **Linux DEB** — binary `splogbook` package, `1.3.0-1`, `amd64`, installed under
  `/opt/SPLogbook` with the launcher `/usr/bin/splogbook`, desktop entry and icon; 27
  negative fixtures; verified install/upgrade/downgrade/reinstall/remove/purge lifecycle.
- **Linux RPM** — `splogbook-1.3.0-1.x86_64`, same `/opt/SPLogbook` layout,
  bundled `libhamlib.so.4` with `RUNPATH=$ORIGIN/lib`; 34 negative fixtures; lifecycle
  verified on Fedora 45 and openSUSE Tumbleweed.
- **Linux Flatpak** — sandboxed `io.github.sp6ina.SPLogbook` bundle on the pinned
  `org.freedesktop.Platform` 26.08 runtime, with all 662 Rust crates pinned by the
  `Cargo.lock` checksums and an offline, locked build. The sandbox is limited to network,
  Wayland/X11, audio, OpenGL and the Secret Service credential store — no filesystem, home
  or device-wide access. Network CAT (`rigctld`, `rotctld`, TCI, FlexRadio, Kenwood LAN,
  Elecraft K4 TCP, `flrig`, WinKeyer), logging, ADIF/Cabrillo, portals and audio work in
  the sandbox; native serial CAT does not and fails closed (documented opt-in override).
  Updates are delivered by Flatpak only. 48 negative fixtures; install, update, re-deploy,
  reinstall and uninstall preserve user data byte-for-byte. Implemented and verified by CI;
  **not published**, **not submitted to Flathub**.
- **Windows Inno Setup user setup** — per-user installer in
  `%LOCALAPPDATA%\Programs\SPLogbook`, no elevation, user data preserved on update and
  uninstall. Built, verified and published by CI.
- **Windows WiX MSI** — per-machine MSI with a fixed `UpgradeCode`, delegated updates
  through `msiexec`, and mutual-exclusion detection against the Inno installer.
  Built, verified and published by CI.
- **Build identity and channels** — `BuildIdentity`, `UpdateChannel`, `--build-info`,
  `--version` and `--diagnostic-version` output; SemVer channel and downgrade policy.
- **Linux support policy snapshot** — `LINUX_SUPPORT_SNAPSHOT_1.3.0-alpha.1.{json,md}`
  (a point-in-time record of the `1.3.0-alpha.1` measurement) declaring kernel and glibc minimums and the supported distribution matrix.

### Changed

- Time handling moved from `chrono` to `jiff 1.0.1`, which clears `RUSTSEC-2026-0543`
  without any `--ignore` entry. LoTW/eQSL received dates are no longer invented.
- The bundled legacy databases and the `v1.2.0` SQLite compatibility code were removed:
  a clean profile now starts with an empty logbook. `v1.2.0` data compatibility is not a
  goal of this line.
- Windows Inno Setup and MSI installers are built, verified and published by the release
  pipeline; the updater uses single-instance protection and delegated update transactions.
- **Linux runtime requirement** is now **kernel 7.0** and **glibc 2.43**
  (`GLIBC_2.43` is the maximum required symbol). Supported distributions: Ubuntu 26.04 LTS,
  Fedora 45, Arch Linux, openSUSE Tumbleweed. Debian 13 (glibc 2.41) and openSUSE Leap 16.1
  (glibc 2.40) are not supported.
- Native Linux CI verification is **fail-closed**: `ldd`, `--version`, `--build-info` and
  the required `GLIBC_2.43` symbol are assertions, runtime libraries are installed from the
  official package manager of each pinned image before verification, and a negative job
  proves that a missing library aborts with a non-zero exit code and no success message.
- Native Windows installer end-to-end tests became explicit opt-in and hermetic: they no
  longer auto-detect artifacts in `dist/`, and without opt-in they are an explicitly
  unexecuted fixture rather than a PASS.

### Security

- `RUSTSEC-2026-0459` (CVE-2026-119375) removed: `rusqlite 0.41.1` /
  `libsqlite3-sys 0.39.1`, bundled SQLite 3.54.1.
- `RUSTSEC-2026-0486` removed: `rustix 1.1.6`.
- `RUSTSEC-2026-0523`, `RUSTSEC-2026-0524` removed: `quinn-proto 0.11.19`.
- `RUSTSEC-2026-0538` removed: `quinn-udp 0.5.16`.
- `cargo audit` exits 0 with no new `--ignore` entries; the previously approved
  `unmaintained`/`yanked` entries are unchanged.
- Update trust chain hardened: manifest-first asset selection, permanent rejection of the
  revoked `splogbook-release-2026-01` key, integrity binding on
  (platform, architecture, package type) + filename + size + SHA-256, downgrade protection,
  and archive path/entry hardening.
- File replacement semantics are documented precisely as
  `JOURNALED_TRANSACTIONAL_REPLACEMENT_VERIFIED`, `CRASH_RECOVERABLE_BY_JOURNAL` and
  **`NOT_POWER_LOSS_ATOMIC`**.

### Fixed

- Opening the logbook on a clean profile no longer fails with `unable to open database
  file`: the `databases` directory is created when it is missing.
- Cabrillo export covers the whole journal and never invents timestamps; sensitive log
  data is redacted without UTF-8 slicing errors; reference downloads are size-bounded and
  written atomically.
- Idle peer timeout, handshake parallelism limit and the concurrent update-lock test are
  now deterministic (virtual time, permit counters) instead of wall-clock dependent.
- The updater journal, lock and transaction records are validated on load and fail closed
  on an unknown version.
- The PowerShell compatibility fallback now restarts the restored `current_executable`
  after a failed health check, never the rejected staging candidate. A regression test
  pins the rollback branch and the real PowerShell fixture uses a valid PE.

### Known limitations

- MSI prerelease versioning for prerelease versions after `1.3.0-alpha.1` is tracked under
  open decision `ADR-12` (Windows Installer error 1638); it does not affect the stable
  `1.3.0` MSI.
- Hardware-in-the-loop validation (NATIVE-7B) is **not executed**: 10 tests remain
  `#[ignore = "hardware-in-the-loop"]`. The open P0 finding **F-14** must be resolved first.
- The Flatpak has **no Flathub submission** and is not part of any GitHub release; it is
  installed from a locally built bundle.
- In the default Flatpak sandbox, native serial CAT (`/dev/ttyUSB*`, `/dev/ttyACM*`) is
  unavailable and fails closed; direct USB device access is unavailable as well.

---

## [1.2.0] — 2026-10-26

Public stable release. Annotated tag `v1.2.0` (tag object
`3ea8d51aab436805107a1cf422e0b35cc301458f`, peeled commit
`6f7d3aaa3b6a54e87b481c142a5b690bcf8b5592`). Immutable.

Release assets:

| Asset | Size | SHA-256 |
|---|---|---|
| `release-manifest.json` | 755 B | `3e29b633db1545a307a6c588abe9f739c50ec500c37434c8c555b0e58e956cb4` |
| `release-manifest.json.sig` | 88 B | `4698556ab52f682d2c2692da1cd34e75ccdd95737b99326adb286a584a58e84f` |
| `SPLogbook-Linux-x86_64.tar.gz` | 20 572 398 B | `3bcfaaf019544f9e8aabf15c216ebc96824d4c2d4ad12ad27bc73ddac08d5f93` |
| `SPLogbook-Windows-x64.zip` | 20 831 936 B | `bd2164e3f73d779b4f8ded93310f6d990db978a67f840a70b4a834eb3b2da4a0` |

Notes:

- The manifest of this release was signed with the key `splogbook-release-2026-01`, which
  was later **revoked** after a key-material incident. The current updater therefore
  rejects `v1.2.0` as `UntrustedKey`; this is intended fail-closed behaviour, not a
  regression. The incident, the rotation and the continuing rejection are documented in
  [`docs/security/SECURITY_KEY_ROTATION.md`](docs/security/SECURITY_KEY_ROTATION.md) and
  [`docs/security/HISTORICAL_RELEASE_AUDIT.md`](docs/security/HISTORICAL_RELEASE_AUDIT.md).
- This release does not include a `SHA256SUMS.txt` asset.

---

## Earlier releases

These releases predate the signed-manifest pipeline and carry no manifest or signature.
They are retained for historical accuracy and are not usable by the auto-updater.

| Version | Published | Notes |
|---|---|---|
| `1.1.0` | 2026-09-29 | Linux `tar.gz` 19 476 625 B and Windows `zip` 20 100 359 B; unsigned, no manifest |
| `1.0.3` | 2026-09-22 | patch release |
| `1.0.2` | 2026-09-22 | patch release |
| `1.0.1` | 2026-09-21 | patch release |
| `1.0.0` | 2026-09-21 | first public build, marked pre-release; Windows-only asset `SPLogbook-v1.0.0-Windows-x64.zip` 12 382 201 B |

The full per-release trust audit (signature presence, key identity, hash verification) is
recorded in
[`docs/security/HISTORICAL_RELEASE_AUDIT.md`](docs/security/HISTORICAL_RELEASE_AUDIT.md).

---

## Release process

Linux packages and Windows installers are built and verified in CI; public release assets
are published only when a `v*` release tag is pushed.
