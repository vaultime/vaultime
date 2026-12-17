// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Every number that tunes the frontend, in one place. The Rust core keeps its
// own list in src-tauri/src/constants.rs, and values shared with it say so.
// Styling values live in Tailwind classes and the theme in index.css.

// Time units

/** One second in milliseconds. */
export const SECOND_MS = 1_000;
/** One minute in milliseconds. */
export const MINUTE_MS = 60 * SECOND_MS;
/** One hour in milliseconds. */
export const HOUR_MS = 60 * MINUTE_MS;
/** One day in milliseconds, ignoring clock changes. */
export const DAY_MS = 24 * HOUR_MS;
/** Seconds in a minute. */
export const SECONDS_PER_MINUTE = 60;
/** Minutes in an hour. */
export const MINUTES_PER_HOUR = 60;
/** Seconds in an hour. */
export const SECONDS_PER_HOUR = 3_600;
/** Hours in a day. */
export const HOURS_PER_DAY = 24;
/** Days in a week. Same as `DAYS_PER_WEEK` in constants.rs. */
export const DAYS_PER_WEEK = 7;
/** Months in a year. */
export const MONTHS_PER_YEAR = 12;
/**
 * Least time played a month or a year needs to tell of its play, to share it
 * and to open from its bar, in milliseconds. Less reads as nothing played.
 */
export const PERIOD_MIN_PLAYED_MS = MINUTE_MS;
/** Monday to Friday. The week starts on Monday. */
export const WORKING_DAYS_PER_WEEK = 5;
/** Saturday and Sunday, the last days of the week. */
export const WEEKEND_DAYS_PER_WEEK = DAYS_PER_WEEK - WORKING_DAYS_PER_WEEK;

// Settings

/** Longest name a PC can have. Same as DEVICE_NAME_MAX_CHARS in constants.rs. */
export const DEVICE_NAME_MAX_CHARS = 40;

/** Automatic local backups kept. Same as AUTO_BACKUP_KEEP in constants.rs. */
export const AUTO_BACKUP_KEEP = 7;
/** Backups of a PC kept in the sync folder. Same as SYNC_BACKUP_KEEP in constants.rs. */
export const SYNC_BACKUP_KEEP = 3;
/** Backups after play of a PC kept in the sync folder beside those. Same as SYNC_AFTER_PLAY_KEEP in constants.rs. */
export const SYNC_AFTER_PLAY_KEEP = 2;
/** Time a program from a game folder runs in front before Discover offers it. Same as `SEEN_RUNNING_MIN` in constants.rs. */
export const SEEN_RUNNING_MIN_MS = 10 * MINUTE_MS;
/** Stretches of one game in front of a phone less than this apart make one session, so held play ends once this passes without the game. Same as `USAGE_JOIN_GAP_MS` in constants.rs. */
export const USAGE_JOIN_GAP_MS = 10 * MINUTE_MS;
/** How long past the end of that gap the page reads again, so the read finds the gap over. */
export const USAGE_LATER_READ_SLACK_MS = 2 * SECOND_MS;
/** How long a cloud check waits for a phone's read of its usage history, so a read that hangs holds up no backup. */
export const USAGE_READ_WAIT_MS = 30 * SECOND_MS;
/** Covers of the games played last over the changes of a release, few enough to leave the corners free. */
export const WHATS_NEW_COVERS = 5;
/** How often the rail looks for programs seen running that wait in Discover. */
export const SEEN_GAMES_CHECK_MS = 10 * MINUTE_MS;
/** How often the running app brings in newer backups from the sync folder. */
export const SYNC_FOLDER_CHECK_MS = HOUR_MS;
/** How long a step on the sync folder waits for copies in all, the core's `SYNC_FOLDER_WAIT_SECS`, past which the section says it still waits. */
export const SYNC_FOLDER_WAIT_MS = 30 * SECOND_MS;
/** How often the sync folder section looks whether a step on the sync folder it did not start still runs. */
export const SYNC_FOLDER_STEP_POLL_MS = 2 * SECOND_MS;
/** Least time between two checks for play of other devices that showing the window starts. */
export const SHOWN_CHECK_MIN_MS = MINUTE_MS;

/** Event the core sends when games, covers or sessions changed. Same as LIBRARY_CHANGED_EVENT in constants.rs. */
export const LIBRARY_CHANGED_EVENT = "library-changed";

/** Event the core sends when it noted how a sync with a paired device went. Same as PAIRING_CHANGED_EVENT in constants.rs. */
export const PAIRING_CHANGED_EVENT = "pairing-changed";

/** Event the core sends once it read the cloud sign-in as the window came in front. Same as CLOUD_SIGN_IN_READ_EVENT in constants.rs. */
export const CLOUD_SIGN_IN_READ_EVENT = "cloud-sign-in-read";

/** Event the core sends once a PC's play settled after a session ended, or once its upload may go. Same as AFTER_PLAY_EVENT in constants.rs. */
export const AFTER_PLAY_EVENT = "after-play";

/** Event the core sends when the key of this device's ledger changed where it stands, as once it read after waiting for the credential store. Same as LEDGER_KEY_CHANGED_EVENT in constants.rs. */
export const LEDGER_KEY_CHANGED_EVENT = "ledger-key-changed";


/** Event the core sends when Settings in the app menu of a Mac was picked. Same as OPEN_SETTINGS_EVENT in constants.rs. */
export const OPEN_SETTINGS_EVENT = "open-settings";

/** Event the core sends when the line of the tray menu that counts the games found was picked. Same as SHOW_FOUND_GAMES_EVENT in constants.rs. */
export const SHOW_FOUND_GAMES_EVENT = "show-found-games";

/** Event the core sends when a show of the window took over the wait of a page awake out of sight, so the page asks again which show it paints for. Same as WINDOW_WAIT_EVENT in constants.rs. */
export const WINDOW_WAIT_EVENT = "window-wait";

// Updates

/** How often a running app looks for a new version. The first look is right at start. */
export const UPDATE_CHECK_INTERVAL_MS = 6 * HOUR_MS;

/** How far an update's download moves before a screen reader hears its share again, in percent, as it moves by one. */
export const UPDATE_SPOKEN_STEP_PERCENT = 10;

/**
 * How long the page waits for the restart into an installed update before it
 * says the restart did not come, longer than the 120 seconds a start waits
 * for a Vaultime that quits (`CORE_LOCK_QUIT_WAIT_SECS` in constants.rs).
 */
export const UPDATE_RESTART_WAIT_MS = 3 * MINUTE_MS;

// Tracking

/** How often the UI asks for running sessions. Same as POLL_INTERVAL in constants.rs. */
export const ACTIVE_POLL_MS = 5 * SECOND_MS;

/** How often the live timer redraws between polls. */
export const LIVE_TICK_MS = SECOND_MS;

/**
 * How far the live timer runs on past a session's last count, as a later tick
 * may find the PC slept meanwhile. Same as MAX_TICK_GAP_MS in constants.rs.
 */
export const MAX_TICK_GAP_MS = 60 * SECOND_MS;

/** Idle threshold for a missing or unreadable setting. Same as DEFAULT_IDLE_THRESHOLD_SECS in constants.rs. */
export const DEFAULT_IDLE_THRESHOLD_SECS = 300;

/** Lowest idle threshold the settings accept. Same as MIN_IDLE_THRESHOLD_SECS in constants.rs. */
export const MIN_IDLE_THRESHOLD_SECS = 5;
/** Highest idle threshold the field takes, a day. Far past it the core can no longer read the value. */
export const MAX_IDLE_THRESHOLD_SECS = DAY_MS / SECOND_MS;
/** Lowest idle time the minus button steps to, in minutes. Typing can go lower. */
export const IDLE_STEP_MIN_MINUTES = 1;
/** Wait after the last change of the idle time before saving it. */
export const IDLE_SAVE_DELAY_MS = 600;

// Cloud

/** Address of the website. Same as WEBSITE_URL in constants.rs. */
export const VAULTIME_URL = "https://vaultime.org";

/** Where the website offers the downloads, for a build whose updates come from there. */
export const DOWNLOAD_PAGE_URL = `${VAULTIME_URL}/#download`;

/** The bug report form on GitHub, opened plain, as the details the player copies stay out of the address. */
export const ISSUE_FORM_URL = "https://github.com/vaultime/vaultime/issues/new?template=bug_report.yml";
/** How long Settings, About says the details were copied and where they go, long enough to read it. */
export const REPORT_COPIED_NOTE_MS = 8_000;

/** Copyright notice in the rail and in Settings, the holder of the SPDX headers. */
export const COPYRIGHT_NOTICE = "© 2026 Dominik Schwimmbeck";

/** How often a signed in app asks the core whether the automatic cloud backup is due, besides when a PC's play settled. */
export const CLOUD_AUTO_BACKUP_CHECK_MS = HOUR_MS;

/** The same on a phone while Vaultime is open, which also checks each time it comes back to the front. */
export const PHONE_CLOUD_CHECK_MS = 15 * MINUTE_MS;

/** Age of a phone's newest cloud backup at which another is due. Same as PHONE_CLOUD_BACKUP_INTERVAL_SECS in the core. */
export const PHONE_CLOUD_BACKUP_INTERVAL_MS = 20 * MINUTE_MS;

/** Age of a PC's newest cloud backup at which another is due once play ended. Same as CLOUD_AFTER_PLAY_INTERVAL_SECS in the core. */
export const CLOUD_AFTER_PLAY_INTERVAL_MS = HOUR_MS;

/**
 * How often the page asks the core how a phone's link to the account goes, on the PC and on the phone.
 * Same as `LINK_POLL_SECS` in `apps/api/src/constants.rs`, which the server's limit for a link works out from.
 */
export const LINK_POLL_MS = 2 * SECOND_MS;

/** How often the page asks the core how the code this PC opened for pairing goes. */
export const PAIRING_POLL_MS = SECOND_MS;
/** How often a dialog that lets a PC into the sync folder looks for the other PC's file there. */
export const SYNC_JOIN_POLL_MS = 2 * SECOND_MS;
/** Minutes a code that lets a PC into the sync folder works. Same as `SYNC_JOIN_CODE` in constants.rs. */
export const SYNC_JOIN_CODE_MINUTES = 10;

/** Random bytes that set one page load's pairing attempts apart. With a count their id stays under PAIRING_ATTEMPT_ID_MAX_BYTES in constants.rs. */
export const ATTEMPT_TOKEN_BYTES = 16;

/** How often a phone syncs with the computers it paired with while Vaultime is in front. */
export const PHONE_PAIRED_SYNC_MS = 15 * MINUTE_MS;

/** How often a phone reads a frame of its camera for a QR code. */
export const SCAN_FRAME_MS = 250;

/** Width a camera frame is scaled to before the core reads it. Below MAX_SCAN_FRAME_PIXELS in the core. */
export const SCAN_FRAME_WIDTH_PX = 720;

/** Shortest new cloud password. Same as `MIN_PASSWORD_CHARS` in `src-tauri/src/constants.rs`. */
export const MIN_CLOUD_PASSWORD_CHARS = 15;
/** Least different characters of a new cloud password. Same as `MIN_PASSWORD_DISTINCT_CHARS` in `src-tauri/src/constants.rs`. */
export const MIN_CLOUD_PASSWORD_DISTINCT_CHARS = 5;
/** Shortest username of a new account. Same as `USERNAME_MIN_CHARS` in `apps/api/src/constants.rs`. */
export const USERNAME_MIN_CHARS = 3;
/** Longest username of a new account. Same as `USERNAME_MAX_CHARS` in `apps/api/src/constants.rs`. */
export const USERNAME_MAX_CHARS = 64;

/** Step between byte units, B to KiB to MiB. */
export const BYTES_PER_KIB = 1_024;

/** Sizes below this many units get one decimal, "4.2 MiB" but "42 MiB". */
export const SIZE_ONE_DECIMAL_BELOW = 10;

/** Browser storage key prefix of the last backup list per account, shown while the server is not reachable. */
export const CLOUD_BACKUPS_CACHE_KEY_PREFIX = "vaultime.cloud.backups.";

// Library and charts

/** Games with their covers at the top of a journal week, the most played first. */
export const JOURNAL_WEEK_GAMES = 8;
/** The shortest bar under a cover at the top of a journal week, as a share of the longest. */
export const JOURNAL_WEEK_BAR_MIN_SHARE = 0.08;
/** Finished sessions a journal week needs before one of them is called its longest. */
export const JOURNAL_RECORD_MIN_SESSIONS = 3;
/** Calendar days that count as recent on the library home, today included. Same as TRAY_RECENT_DAYS in constants.rs. */
export const RECENT_DAYS = 7;

/** The library grid marks a game Suspicious or Recovered only for sessions this many days old or newer. The game page counts all of them. */
export const TRUST_BADGE_RECENT_DAYS = 30;

/** Days in the game page's daily history, today included. */
export const GAME_HISTORY_DAYS = 30;
/** Months in the game page's monthly history, this month included. */
export const GAME_HISTORY_MONTHS = 12;

/** Shortest visible bar in a chart, in percent of its height, so small days still show. */
export const CHART_MIN_BAR_PERCENT = 3;
/** Least room between two names under a chart's columns, in pixels, or the earlier one is left out. */
export const AXIS_LABEL_GAP_PX = 8;

/** How often the pages read again what moves while a game runs: the library's totals and marks, Home's recent play, the journal's week and a game's history. */
export const LIVE_TOTALS_REFRESH_MS = MINUTE_MS;
/** How often Stats reads its year again while a game runs, as a year moves little in a minute. */
export const STATS_REFRESH_MS = 5 * MINUTE_MS;

/** Games a chart's hover card names before it sums up the rest. */
export const PLAY_CARD_GAMES = 5;

/** Games the rail lists under Recently played. */
export const RAIL_RECENT_GAMES = 5;
/** Days without play after which Home says a game set to Playing was not played since its month. */
export const PICK_UP_QUIET_DAYS = 60;

/** Game results in the command palette before typing. */
export const PALETTE_GAMES_IDLE = 5;
/** Game results in the command palette while typing. */
export const PALETTE_GAMES_SEARCHING = 8;
/** Notes the command palette finds at most for a search, those of the newest sessions. */
export const PALETTE_NOTES_SEARCHING = 6;
/** Characters of the longest word typed from which the command palette looks in notes, as one letter is in nearly every note. */
export const PALETTE_NOTES_MIN_CHARS = 2;
/** Letters as a reader counts them, a letter with its accents or a joined emoji as one, of a note around its first match that a hit in the command palette shows. */
export const PALETTE_NOTE_SNIPPET_GRAPHEMES = 96;
/** Of those, the most that come before the match. */
export const PALETTE_NOTE_SNIPPET_LEAD_GRAPHEMES = 32;

/** Smallest size a long title in a header shrinks to before it wraps, in CSS pixels. */
export const HERO_TITLE_MIN_FONT_PX = 32;

// Game page

/** Launchers whose games also count by any game program in their install folder. Same as FOLDER_MATCH_LAUNCHERS in constants.rs. */
export const FOLDER_MATCH_LAUNCHERS = [
  "steam",
  "epic",
  "gog",
  "heroic",
  "battlenet",
  "riot",
  "hoyoplay",
  "ubisoft",
  "ea",
  "rockstar",
  "xbox",
  "amazon",
  "itch",
  "wargaming",
];

/** Sessions listed before "Show all". */
export const GAME_RECENT_SESSIONS = 8;

/** Notable integrity events listed in a game's event log. */
export const EVENT_LOG_LIMIT = 12;

// Cover crop

/**
 * Width over height of a cover. Same as `COVER_WIDTH_PX / COVER_HEIGHT_PX` in
 * `constants.rs`.
 */
export const COVER_ASPECT = 3 / 4;
/** Width of a cover in pixels. Same as `COVER_WIDTH_PX` in `constants.rs`. */
export const COVER_WIDTH_PX = 720;
/** Above this many cover pixels per image pixel the crop dialog warns that the cover may look soft. */
export const CROP_SOFT_SCALE = 2;

/**
 * How far the crop dialog zooms out, as a share of the zoom that fits the
 * whole image, so a logo can keep a margin. `CROP_MAX_FRAME_OF_FIT` in
 * `constants.rs` allows more.
 */
export const CROP_MIN_ZOOM_OF_FIT = 0.5;
/** How far the crop dialog zooms in, as a multiple of the zoom that fills the cover. */
export const CROP_MAX_ZOOM_OF_FILL = 4;

/**
 * Images at least this wide for their height open fitted whole, so a wide
 * logo is not cut. Taller ones open filling the cover.
 */
export const CROP_FIT_MIN_ASPECT = 0.9;

/** One arrow key moves the image by this share of the frame. */
export const CROP_KEY_PAN_SHARE = 0.02;
/** One plus or minus key, or one wheel notch, zooms by this factor. */
export const CROP_ZOOM_STEP = 1.1;
/** Wheel distance in pixels that counts as one notch. */
export const CROP_WHEEL_NOTCH_PX = 100;
/** Crops closer than this in every edge, in fractions of the image, are the same crop. */
export const CROP_SAME_TOLERANCE = 1e-6;
/** Slider steps between the smallest and largest zoom. */
export const CROP_SLIDER_STEPS = 200;

/**
 * Source of artwork the player added, as the core names it. Everything else
 * Vaultime found. Same as `PLAYER_ARTWORK_SOURCE` in constants.rs.
 */
export const PLAYER_ARTWORK_SOURCE = "user_picked";

/** File types the cover and background pickers offer. The core reads all of them. */
const ARTWORK_EXTENSIONS = [
  "png",
  "jpg",
  "jpeg",
  "webp",
  "gif",
  "bmp",
  "ico",
  "tif",
  "tiff",
  "tga",
  "qoi",
  "pbm",
  "pgm",
  "ppm",
  "pnm",
  "pam",
  "svg",
];
/**
 * The same types for the file dialog. GTK on Linux matches extensions with
 * their case, so the upper case spelling is offered too. Android's picker
 * offers the MIME types they name.
 */
export const ARTWORK_DIALOG_EXTENSIONS = [
  ...ARTWORK_EXTENSIONS,
  ...ARTWORK_EXTENSIONS.map((extension) => extension.toUpperCase()),
];
/**
 * The types a phone's picker offers: those and the photo types of phone
 * cameras, which the core cannot read and Android turns into PNG for it as
 * it copies them (`openPictureFrom` in `DocumentsPlugin.kt`). Android names
 * the MIME type of AVIF from Android 12 on, the first that reads it.
 */
export const PHONE_ARTWORK_DIALOG_EXTENSIONS = [...ARTWORK_DIALOG_EXTENSIONS, "heic", "heif", "avif"];

// Journal

/** Hours between the labels under a day's 24 hour strip. */
export const JOURNAL_TICK_HOURS = 6;

/** Narrowest span on the strip, in percent of the day, so short sessions still show. */
export const JOURNAL_MIN_SPAN_PERCENT = 0.8;

/** How long both parts of a session past midnight stay marked after a jump from one to the other, and a day after a jump to it. */
export const JOURNAL_LINK_FLASH_MS = 1800;

/** How far the page may stand from where a jump's hold scrolled it and still count as scrolled by the hold, as offsets round to device pixels. */
export const JUMP_HOLD_SLACK_PX = 1;

// Time phrases

/** Below this a change of the clock shows its seconds, which tell it apart from the two minutes a session's clock may move. */
export const CLOCK_CHANGE_SECONDS_MAX_MS = 10 * MINUTE_MS;
/** Longest session that reads as a quick look. Same as SESSION_QUICK_MAX_MS in constants.rs. */
export const SESSION_QUICK_MAX_MS = 20 * MINUTE_MS;
/** Longest session that reads as short. Same as SESSION_SHORT_MAX_MS in constants.rs. */
export const SESSION_SHORT_MAX_MS = HOUR_MS;
/** Longest session that reads as a plain session, longer ones are long. Same as SESSION_PLAIN_MAX_MS in constants.rs. */
export const SESSION_PLAIN_MAX_MS = 2 * HOUR_MS;
/** Longest session that reads as long, longer ones are marathons. Same as SESSION_LONG_MAX_MS in constants.rs. */
export const SESSION_LONG_MAX_MS = 4 * HOUR_MS;

/** Time away from a game after which a session reads as a return. */
export const SESSION_RETURN_MIN_MS = 14 * DAY_MS;
/** Playtime from before Vaultime under this counts as none, so a game with it can have a first session. Same as EARLIER_PLAYTIME_MIN_MS in constants.rs. */
export const EARLIER_PLAYTIME_MIN_MS = MINUTE_MS;
/** Share of idle time in percent from which a session reads as left running. Same as SESSION_LEFT_RUNNING_MIN_PERCENT in constants.rs. */
export const SESSION_LEFT_RUNNING_MIN_PERCENT = 60;
/** Shortest session that can read as left running. Same as SESSION_LEFT_RUNNING_MIN_MS in constants.rs. */
export const SESSION_LEFT_RUNNING_MIN_MS = 30 * MINUTE_MS;
/** Play past midnight before a session reads as going into the small hours. */
export const SESSION_PAST_MIDNIGHT_MIN_MS = 30 * MINUTE_MS;
/** Durations under an hour round to this in sentences, longer ones to the half hour. */
export const SESSION_WORDS_MINUTE_STEP_MS = 5 * MINUTE_MS;
/** Share of a week's playtime one game needs to be named in the week sentence. */
export const WEEK_TOP_GAME_MIN_SHARE = 0.6;
/** Share of a year's active time its top game needs to pass for "mostly in" on the year card. */
export const MOSTLY_IN_MIN_SHARE = 0.5;

/** Days back the first "Last played" group of All games reaches. */
export const PLAYED_GROUP_WEEK_DAYS = 7;
/** Days back the second "Last played" group reaches. */
export const PLAYED_GROUP_MONTH_DAYS = 30;
/** Days back the third "Last played" group reaches. Older play comes after it. */
export const PLAYED_GROUP_YEAR_DAYS = 365;

/** Share of a launcher's tracked time one game needs to be named in its sentence, "most of it in Elden Ring". */
export const LAUNCHER_TOP_GAME_MIN_SHARE = 0.5;

/** Sessions in a part of the day before it can count as a habit. */
export const HABIT_MIN_SESSIONS = 3;
/** Share of runtime a part of the day needs to count as a habit. */
export const HABIT_MIN_SHARE = 0.5;

/** Under this many minutes a time reads "Just now". */
export const JUST_NOW_MINUTES = 2;

/** Within this many days a date reads as a weekday, after that as a month. */
export const WEEKDAY_NAME_DAYS = 7;

/** Hours where the parts of the day begin, 24 hour clock. Night wraps past midnight. */
export const DAY_PART_HOURS = { morning: 5, afternoon: 12, evening: 17, night: 22 };

/** Longest note on a session, in characters. Same as SESSION_NOTE_MAX_CHARS in constants.rs. */
export const SESSION_NOTE_MAX_CHARS = 280;

/** Launcher name of Steam. Same as STEAM_SOURCE in constants.rs. */
export const STEAM_LAUNCHER = "steam";

/** Launcher name of the games of a phone. Same as ANDROID_SOURCE in constants.rs. */
export const ANDROID_LAUNCHER = "android";

/** Platform of a stand-in device, one whose sessions came without its record. Same as STAND_IN_PLATFORM in constants.rs. */
export const STAND_IN_PLATFORM = "unknown";

/** What the play of a stand-in game counts for, as it names no launcher. Same as STAND_IN_LAUNCHER in constants.rs. */
export const STAND_IN_LAUNCHER = "stand_in";

/** Longest session a player can add by hand, in hours. Same as MANUAL_SESSION_MAX in constants.rs. */
export const MANUAL_SESSION_MAX_HOURS = 24;
/** A session added by hand starts this long ago unless the player picks a time. */
export const MANUAL_SESSION_DEFAULT_AGO_MS = 2 * HOUR_MS;

// Stats page

/** Smallest dot of the week clock for an hour with any play, in percent of its cell. */
export const WEEK_CLOCK_MIN_DOT_PERCENT = 22;
/** Games listed on the stats page, the rest are left out. */
export const STATS_TOP_GAMES = 8;
/** Time played per day, games side by side counted once, at which the year heatmap turns one step brighter. */
export const HEATMAP_STEPS_MS = [30 * MINUTE_MS, HOUR_MS, 2 * HOUR_MS, 4 * HOUR_MS];
/**
 * The year heatmap shows the months as small calendars in a box narrower
 * than this, in CSS pixels at the default text size, where 53 weeks side by
 * side would leave days too small to see or to tap.
 */
export const HEATMAP_MONTHS_BELOW_PX = 540;
/** The font size of a page at the default text size, which a larger text size grows from. Fixed by CSS. */
export const DEFAULT_FONT_PX = 16;
/** A game shows among those left running from this much runtime in the year. */
export const STATS_IDLE_MIN_RUNTIME_MS = 2 * HOUR_MS;
/** A game shows among those left running from this share of idle runtime. */
export const STATS_IDLE_MIN_SHARE = 0.25;
/** Games shown among those left running. */
export const STATS_IDLE_GAMES = 3;

// Share card

/** Sizes of the year card in pixels, for posts, square feeds and stories. */
export const SHARE_FORMATS = {
  wide: { width: 1200, height: 675 },
  square: { width: 1080, height: 1080 },
  story: { width: 1080, height: 1920 },
} as const;
/** Games the year card names in each format, the most active first. */
export const SHARE_TOP_GAMES = { wide: 3, square: 4, story: 5 } as const;
/** A year with fewer days played reads as a quiet one on the card. */
export const SHARE_QUIET_MAX_DAYS = 10;
/** A month with fewer days played reads as a quiet one on the card. */
export const SHARE_QUIET_MONTH_MAX_DAYS = 4;
/** The most marks under one line of the journal or a game's page. */
export const JOURNAL_LINE_MARKS_MAX = 2;
/** The most marks under the lines of one day of the journal, its first lines first. */
export const JOURNAL_DAY_MARKS_MAX = 3;
/** The library's header shows a mark of the game in front from this many days back, today included. */
export const HERO_MARK_RECENT_DAYS = 7;
/** The recap of the month before shows at the top of the journal on this many first days of a month, which always hold a weekend. */
export const MONTH_RECAP_JOURNAL_DAYS = 7;
/** A month with less time played gets no recap at the top of the journal. */
export const MONTH_RECAP_MIN_PLAYED_MS = HOUR_MS;
/** Most covers a fact of the month's recap shows beside it. */
export const MONTH_RECAP_FACT_COVERS = 2;
/** Home tells how far the next hour mark is from this much of the way there on. */
export const MILESTONE_NEAR_PROGRESS = 0.8;
/** Games in the top chapter of Year in games. */
export const YEAR_STORY_TOP_GAMES = 5;
/** Games named for the week with the most play in Year in games. */
export const YEAR_STORY_WEEK_GAMES = 3;
/** Launchers in the chapter on where the hours came from. */
export const YEAR_STORY_LAUNCHERS = 5;
/** Covers in the chapter on games finished in the year. */
export const YEAR_STORY_FINISHED_COVERS = 6;
/** How long a chapter's big number counts up the first time it shows. */
export const YEAR_STORY_COUNT_UP_MS = 900;
/** Blur of the game art behind a chapter of Year in games about more than that game, in pixels. */
export const YEAR_STORY_ART_BLUR_PX = 40;
/** From this share on, prose calls a part of the hours nearly all of them. */
export const SHARE_WORDS_NEARLY_ALL = 0.9;
/** From this share on, prose calls a part of the hours most of them. */
export const SHARE_WORDS_MOST = 0.6;
/** Below this share, prose calls a part of the hours a small one. */
export const SHARE_WORDS_SMALL = 0.07;
/** How far a share may be from a half, a third or a quarter and still read as about that much. */
export const SHARE_WORDS_ABOUT = 0.06;
/** Share of a day's pitch in the calendar of the year card that its square covers, the rest is the gap. */
export const SHARE_CALENDAR_CELL_SHARE = 0.8;
/** Covers on the card are blurred by drawing them this many times smaller and back up. */
export const SHARE_BACKDROP_SHRINK = 24;
/** How long "Copied" shows after copying the card. */
export const SHARE_COPIED_NOTE_MS = 2_500;

/** Numbers up to this are written as words in prose, larger ones as digits. */
export const NUMBER_WORDS_MAX = 999;

// Game tints

/** Hue of the violet accent swatch in OKLCH, in degrees, the violet the logo had before. */
export const BRAND_HUE_DEG = 293;

/**
 * Chroma of each tint role and its lightness in dark and light mode, the hue
 * comes from the game. Light mode turns the dark field into a pale one with
 * dark ink.
 */
export const TINT_LEVELS = {
  fill: { chroma: 0.06, dark: 0.3, light: 0.9 },
  edge: { chroma: 0.07, dark: 0.38, light: 0.82 },
  ink: { chroma: 0.045, dark: 0.93, light: 0.24 },
  soft: { chroma: 0.05, dark: 0.85, light: 0.34 },
  muted: { chroma: 0.06, dark: 0.77, light: 0.45 },
  wash: { chroma: 0.035, dark: 0.19, light: 0.965 },
};
/**
 * The wash of a header in a tint, in percent of its box: its field color at
 * `x` and `y`, reaching `width` and `height` far, and all wash from
 * `washFrom` of the way out. The year card draws the same on its canvas.
 */
export const TINT_WASH_PERCENT = { x: 90, y: 0, width: 120, height: 150, washFrom: 60 };

/**
 * Lightness of the marks that tell games apart, as in the journal, in dark
 * and light mode, and the chroma of marks for games without artwork.
 */
export const MARK_LEVELS = { lightness: { dark: 0.72, light: 0.53 }, chroma: 0.125 };

/** Marks are this much more colorful than the art, which reads as dull at the size of a bar. */
export const MARK_CHROMA_BOOST = 1.5;
/** Marks take at least this chroma, so a muted cover still reads as a color. */
export const MARK_MIN_CHROMA = 0.1;
/** Marks take at most this chroma, so a vivid cover does not glare. */
export const MARK_MAX_CHROMA = 0.21;

/**
 * OKLCH lightness of the grey marks for black, white and grey artwork in dark
 * and light mode, the first game of the week takes the first.
 */
export const MARK_NEUTRAL_LIGHTNESS = { dark: [0.84, 0.64, 0.95], light: [0.42, 0.6, 0.24] };

/** Chroma of the tinted greys that black, white and grey art gets once the grey steps run out. */
export const MARK_TINTED_GREY_CHROMA = 0.04;

/** Games shown side by side keep their hues at least this far apart, in degrees. */
export const MARK_MIN_HUE_GAP_DEG = 30;

/** No sRGB color has more OKLCH chroma than this. */
export const GAMUT_SEARCH_MAX_CHROMA = 0.4;
/** Halvings when searching the most chroma inside sRGB, enough for three decimals. */
export const GAMUT_SEARCH_STEPS = 12;

// Colors of art. The core works out the colors of covers with the constants
// of the same names in constants.rs. Here the lightness of a picture of your
// own and the sample art of the preview read them.

/** Art is scaled down to this many pixels square before reading colors. */
export const TINT_SAMPLE_PX = 32;

/** Pixels more transparent than this alpha byte are skipped. */
export const TINT_MIN_ALPHA = 128;

/** Pixels darker than this OKLab lightness are skipped as black. */
export const TINT_MIN_LIGHTNESS = 0.12;
/** Pixels lighter than this OKLab lightness are skipped as white. */
export const TINT_MAX_LIGHTNESS = 0.96;

/** Pixels with less OKLab chroma than this count as grey. */
export const TINT_COLORFUL_MIN_CHROMA = 0.04;
/** Art with a smaller share of colorful pixels is black, white or grey. */
export const TINT_COLORFUL_MIN_SHARE = 0.05;
/** A second main color of art is at least this far from the first around the color wheel, in degrees. */
export const TINT_SECOND_MIN_GAP_DEG = 60;
/** A second main color of art counts when it has at least this share of the colorfulness of the first. */
export const TINT_SECOND_MIN_SHARE = 0.4;
/** Bands the color wheel is cut into when looking for the main color of art. */
export const TINT_HUE_BINS = 24;

/** Mean OKLab chroma of a typical colorful cover, it maps to full tint strength. */
export const TINT_TYPICAL_CHROMA = 0.09;

/** How far the tint of colorful art may fade towards grey. Black, white and grey art goes all the way. */
export const TINT_MIN_STRENGTH = 0.2;
/** How far a tint may go past the default colorfulness. */
export const TINT_MAX_STRENGTH = 1.2;

// Appearance

/**
 * Ground tones: the hue of the ground and how colorful it is, where 1 is the
 * violet ink Vaultime started with. Graphite, the default, keeps little of
 * it, so cover art carries the color.
 */
export const GROUNDS = {
  vault: { hue: 300, chroma: 0.45 },
  graphite: { hue: 260, chroma: 0.15 },
  midnight: { hue: 252, chroma: 1.25 },
  moss: { hue: 160, chroma: 0.85 },
  umber: { hue: 55, chroma: 0.9 },
  garnet: { hue: 10, chroma: 1 },
} as const;

/**
 * Lightness and chroma of each ground token in dark and light mode, at a
 * ground chroma of 1. The window shows between the panels, a step darker
 * than the page on them. Text comes in three clear steps. Light grounds are
 * tinted paper, colorful enough that each ground tone shows, with surfaces a
 * little lighter than the page.
 */
export const GROUND_LEVELS = {
  window: { dark: { lightness: 0.135, chroma: 0.0105 }, light: { lightness: 0.925, chroma: 0.024 } },
  ink: { dark: { lightness: 0.176, chroma: 0.019 }, light: { lightness: 0.955, chroma: 0.02 } },
  surface: { dark: { lightness: 0.208, chroma: 0.022 }, light: { lightness: 0.985, chroma: 0.009 } },
  raised: { dark: { lightness: 0.234, chroma: 0.0255 }, light: { lightness: 0.915, chroma: 0.03 } },
  rule: { dark: { lightness: 0.25, chroma: 0.028 }, light: { lightness: 0.885, chroma: 0.032 } },
  hairline: { dark: { lightness: 0.288, chroma: 0.03 }, light: { lightness: 0.855, chroma: 0.036 } },
  "hairline-strong": { dark: { lightness: 0.347, chroma: 0.039 }, light: { lightness: 0.78, chroma: 0.045 } },
  idle: { dark: { lightness: 0.395, chroma: 0.054 }, light: { lightness: 0.75, chroma: 0.05 } },
  faint: { dark: { lightness: 0.64, chroma: 0.04 }, light: { lightness: 0.48, chroma: 0.042 } },
  soft: { dark: { lightness: 0.78, chroma: 0.035 }, light: { lightness: 0.33, chroma: 0.035 } },
  text: { dark: { lightness: 0.96, chroma: 0.009 }, light: { lightness: 0.2, chroma: 0.03 } },
};

/**
 * Fixed accent colors to pick from. Each keeps its hue, and its chroma is
 * cut to what fits sRGB at the accent lightness of the mode.
 */
export const ACCENT_SWATCHES = {
  violet: { hue: BRAND_HUE_DEG, chroma: 0.187 },
  blue: { hue: 255, chroma: 0.16 },
  teal: { hue: 195, chroma: 0.13 },
  green: { hue: 150, chroma: 0.16 },
  orange: { hue: 50, chroma: 0.17 },
  rose: { hue: 5, chroma: 0.18 },
} as const;

/**
 * Lightness of the accent, of the accent under the pointer and of text on
 * the accent, per mode. Every accent takes these, so any color reads on the
 * ground. Grey accents take their own lightness.
 */
export const ACCENT_LEVELS = {
  dark: { lightness: 0.678, hover: 0.748, ink: 0.183, inkChroma: 0.04, grey: 0.86, greyHover: 0.93 },
  light: { lightness: 0.48, hover: 0.41, ink: 0.985, inkChroma: 0.01, grey: 0.3, greyHover: 0.22 },
};

/** Chroma of the accent under the pointer, relative to the accent. */
export const ACCENT_HOVER_CHROMA_SCALE = 0.77;
/** A picked color with less chroma than this is a grey accent. */
export const ACCENT_GREY_MAX_CHROMA = 0.03;
/** Colorful accents take at least this chroma, so they still read as a color. */
export const ACCENT_MIN_CHROMA = 0.08;

/** Warning, recovered and error colors per mode. */
export const SIGNAL_LEVELS = {
  amber: { dark: { lightness: 0.808, chroma: 0.127, hue: 75 }, light: { lightness: 0.5, chroma: 0.115, hue: 62 } },
  sky: { dark: { lightness: 0.755, chroma: 0.126, hue: 260 }, light: { lightness: 0.49, chroma: 0.15, hue: 258 } },
  destructive: {
    dark: { lightness: 0.737, chroma: 0.162, hue: 17 },
    light: { lightness: 0.52, chroma: 0.185, hue: 22 },
  },
};

/** Lightness of shadows under covers and panels, per mode. */
export const SCRIM_LIGHTNESS = { dark: 0, light: 0.32 };
/** Lightness of the faint washes on hover and around covers, per mode. */
export const GLINT_LIGHTNESS = { dark: 1, light: 0.18 };

/** Where the background comes from: the art of the game in front, a picture or nothing. */
export const BACKGROUND_SOURCES = ["game", "picture", "none"] as const;
/** Share of the ground laid over the background picture, in percent. */
export const BACKGROUND_DIM_PERCENT = { min: 40, max: 95, default: 55 };
/** Blur of the background picture, in pixels. */
export const BACKGROUND_BLUR_PX = { min: 0, max: 64, default: 44 };
/** The text sizes a desktop offers, in percent. A phone follows the text size of its system. */
export const TEXT_SIZE_CHOICES_PERCENT = [100, 115, 130, 150] as const;
/** The text size a desktop starts at, in percent. */
export const DEFAULT_TEXT_SIZE_PERCENT = 100;
/** How much more colorful the blurred background picture is drawn, 1 as it is. */
export const BACKGROUND_SATURATION = 1.5;
/**
 * Art closer to the text color than this on average, in OKLab lightness
 * counted from the ground, is dimmed more, so text keeps its contrast: light
 * art in dark mode, dark art in light mode.
 */
export const BACKGROUND_CONTRAST_LIGHTNESS = 0.5;
/** Extra dim for that art, in percent per unit of lightness past that line. */
export const BACKGROUND_CONTRAST_DIM_PER_LIGHTNESS = 50;
/** Opacity of tinted headers in front of a background picture, in percent. */
export const BACKGROUND_HEADER_OPACITY_PERCENT = 30;
/** How long back waits at most for a page to grow to where it was left, before it settles for less. */
export const SCROLL_RESTORE_MS = 600;
/** Opacity of the panels in front of a background picture, in percent. */
export const BACKGROUND_PANEL_OPACITY_PERCENT = 62;
/** Share of the way faint and soft text move to the color of text at the most contrast a system asks for. */
export const CONTRAST_TEXT_SHARE = 0.5;
/** Share of the way rules and lines move to faint text at the most contrast a system asks for. */
export const CONTRAST_LINE_SHARE = 0.3;
/** Wait after the last move of a slider or the color picker before the value is saved. */
export const APPEARANCE_SAVE_DELAY_MS = 400;
/** A blurred picture reaches this many blur radii past each edge, so the blur does not fade there. */
export const BACKGROUND_BLUR_BLEED = 2;
/** Blur of the art behind a tinted header, in pixels. */
export const HEADER_ART_BLUR_PX = 22;
/** How much more colorful the art behind a header is drawn, 1 as it is. */
export const HEADER_ART_SATURATION = 1.4;
/** Blur in pixels of the small canvas a still blur is drawn into, which the window then scales up. */
export const STILL_BLUR_SMALL_RADIUS_PX = 2;
/** Box blur passes a still blur makes where canvas filters are missing. Two come close to the Gaussian blur of CSS. */
export const STILL_BLUR_BOX_PASSES = 2;
/** Hues around the wheel on the swatch that opens the color picker. */
export const ACCENT_WHEEL_STEPS = 6;
/** The look of a new install, lit by the game in front on a graphite ground. */
export const DEFAULT_LOOK = { mode: "dark", ground: "graphite", accent: "game" } as const;
/** The accent setting that takes the color of the art of the game in front. */
export const GAME_ACCENT = "game";
/** The accent while the game in front has no strong color, a grey the theme makes a light neutral. */
export const NO_GAME_ACCENT = "#808080";
/**
 * Least time between two updates of the icons and the title bar, while a color
 * is dragged in the picker. A single change goes out at once.
 */
export const WINDOW_LOOK_INTERVAL_MS = 120;
/** Key of the copy of the look in local storage, read before the first paint. public/theme-boot.js repeats it. */
export const APPEARANCE_CACHE_KEY = "vaultime.appearance";
/** Key of the game of Home in local storage, so a start shows its art and color at once. */
export const APPEARANCE_GAME_CACHE_KEY = "vaultime.appearance-game";

/**
 * Windows narrower than this, in CSS pixels, take the compact shell of a
 * phone: a bar of tabs at the bottom and an app bar over each page. It is the
 * compact width class of Material.
 */
export const COMPACT_WIDTH_PX = 600;
/** Windows lower than this take it as well, as a phone held across does. The compact height class of Material. */
export const COMPACT_HEIGHT_PX = 480;
/**
 * Windows from this width take the shell of a desktop, and narrower ones that
 * are not compact the narrow rail. The expanded width class of Material.
 */
export const EXPANDED_WIDTH_PX = 840;
