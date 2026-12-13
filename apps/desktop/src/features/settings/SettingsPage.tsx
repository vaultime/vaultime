// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useCallback, useEffect, useRef, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { Eye } from "lucide-react";
import { Notice, PageHeader, PageRow, PageSection } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { useLibrary } from "@/features/library/library-context";
import { SETTINGS_UNREAD, useSettings, type SettingsState } from "@/features/settings/settings-context";
import { AboutSection } from "@/features/settings/AboutSection";
import { AppearanceSection } from "@/features/settings/AppearanceSection";
import { CloudBackupSection } from "@/features/settings/CloudBackupSection";
import { DetectionSection } from "@/features/settings/DetectionSection";
import { EarlierPlaytimeSection } from "@/features/settings/EarlierPlaytimeSection";
import { ExportSection } from "@/features/settings/ExportSection";
import { IdleStepper } from "@/features/settings/IdleStepper";
import { IgnoredSection } from "@/features/settings/IgnoredSection";
import { LocalBackupsSection, type BackupsRead } from "@/features/settings/LocalBackupsSection";
import { LoginItemRow } from "@/features/settings/LoginItemRow";
import { OtherPcsSection } from "@/features/settings/OtherPcsSection";
import { PairedDevicesSection } from "@/features/settings/PairedDevicesSection";
import { SyncFolderSection } from "@/features/settings/SyncFolderSection";
import { ThisPcSection } from "@/features/settings/ThisPcSection";
import { WindowSection } from "@/features/settings/WindowSection";
import { IDLE_SAVE_DELAY_MS } from "@/lib/constants";
import { CAN, DEVICE, loginItem, MAC } from "@/lib/platform";
import { SETTINGS, type SettingSpec } from "@/lib/settings";
import * as api from "@/lib/tauri";
import type { LoginItem, TrackingDiagnostics, TrayStatus } from "@/lib/types";
import { describeError, logFailure } from "@/lib/utils";
import { useScrollToAnchor } from "@/lib/anchors";
import { loadReleaseNotes, type Release } from "@/lib/whats-new";
import { numberWords, platformName } from "@/lib/words";

/** Where Vaultime waits while its window is closed: the menu bar and the Dock on a Mac, the tray elsewhere. */
const TRAY = MAC ? "menu bar and the Dock" : "tray";

const TRAY_HINTS: Record<TrayStatus, string> = {
  shown: `Vaultime stays in the ${TRAY}. Quit it from its menu there.`,
  hidden: "No tray icons here, so closing hides Vaultime. Start Vaultime again to show it. To quit, turn this off and close the window.",
  none: "No tray here, so closing hides Vaultime. Start Vaultime again to show it. To quit, turn this off and close the window.",
};

/** The value of a read the page can do without, or why it failed, so the page says so in its place. */
type Read<T> = { value: T; error: null } | { value: null; error: string };

/** A device that waits nowhere in the background, as a phone, whose core answers neither read. */
const NO_TRAY: Read<TrayStatus> = { value: "none", error: null };
const NO_LOGIN_ITEM: Read<LoginItem> = { value: "off", error: null };

function read<T>(promise: Promise<T>): Promise<Read<T>> {
  return promise.then(
    (value) => ({ value, error: null }),
    (error: unknown) => ({ value: null, error: describeError(error) }),
  );
}

/** What the switches of the page show for the saved settings. */
function switchesFrom(get: SettingsState["get"]) {
  return {
    idleSeconds: get(SETTINGS.idleThreshold),
    closeToTray: get(SETTINGS.closeToTray),
    autoDiscover: get(SETTINGS.autoDiscover),
    journalScreenshots: get(SETTINGS.journalScreenshots),
    autoBackup: get(SETTINGS.autoBackup),
    backgroundActive: get(SETTINGS.backgroundActive),
  };
}

/**
 * Settings, which shows no switch over settings that could not be read, as
 * it would show the defaults as saved and save over the real ones.
 */
export function SettingsPage() {
  const { read } = useSettings();
  return read ? <SettingsRead /> : <SettingsUnread />;
}

/** Says the settings could not be read, with Try again. */
function SettingsUnread() {
  const { reload } = useSettings();
  const [problem, setProblem] = useState<string | null>(null);
  const [reading, setReading] = useState(false);

  async function readAgain() {
    setReading(true);
    try {
      await reload();
    } catch (readError) {
      setProblem(describeError(readError));
    } finally {
      setReading(false);
    }
  }

  return (
    <div className="pb-16">
      <PageHeader overline="Vaultime" title="Settings" />
      <div className="px-(--gutter)">
        <Notice tone="warning" className="mt-6">
          <span>
            {SETTINGS_UNREAD}
            {problem && ` ${problem}`}
          </span>
          <Button variant="outline" size="sm" onClick={() => void readAgain()} disabled={reading}>
            Try again
          </Button>
        </Notice>
      </div>
    </div>
  );
}

function SettingsRead() {
  const { refresh, summaries } = useLibrary();
  const { get, save, reloads } = useSettings();
  // Read once when the page opens, as the switches keep their own state.
  const [initial] = useState(() => switchesFrom(get));
  const [loaded, setLoaded] = useState(false);
  // What the command palette asked for, like ?do=backup, once the page is there.
  const [params, setParams] = useSearchParams();
  const intent = loaded ? params.get("do") : null;
  // A read that failed says so at the top, a step in one of the page's own sections in that section.
  const [error, setError] = useState<string | null>(null);
  const [trackingError, setTrackingError] = useState<string | null>(null);
  const [backgroundError, setBackgroundError] = useState<string | null>(null);
  const [journalError, setJournalError] = useState<string | null>(null);
  const [hiddenError, setHiddenError] = useState<string | null>(null);
  const [idleSeconds, setIdleSeconds] = useState(initial.idleSeconds);
  // The idle time saved last, and a change still waiting to be saved.
  const savedIdle = useRef(initial.idleSeconds);
  const pendingIdle = useRef<{ seconds: number; timer: number } | null>(null);
  // A restore saves another idle time, which a failed change falls back to.
  useEffect(() => {
    savedIdle.current = get(SETTINGS.idleThreshold);
  }, [get]);
  const [backgroundActive, setBackgroundActive] = useState(initial.backgroundActive);
  // How Vaultime tracks, null while it is read.
  const [diagnostics, setDiagnostics] = useState<Read<TrackingDiagnostics> | null>(null);
  const tracking = diagnostics?.value ?? null;
  const [backups, setBackups] = useState<BackupsRead>({
    autoBackup: true,
    folder: "",
    snapshots: [],
    folderError: null,
    snapshotsError: null,
  });
  const [appVersion, setAppVersion] = useState<Read<string> | null>(null);
  const [release, setRelease] = useState<Release | null>(null);
  const [showingWhatsNew, setShowingWhatsNew] = useState(false);
  const [tray, setTray] = useState(NO_TRAY);
  const [closeToTray, setCloseToTray] = useState(initial.closeToTray);
  const [startsAtLogin, setStartsAtLogin] = useState(NO_LOGIN_ITEM);
  const [autoDiscover, setAutoDiscover] = useState(initial.autoDiscover);
  const [journalScreenshots, setJournalScreenshots] = useState(initial.journalScreenshots);
  // A restore replaces these settings, and the switches take the restored ones.
  const [seenReloads, setSeenReloads] = useState(reloads);
  if (reloads !== seenReloads) {
    const restored = switchesFrom(get);
    setSeenReloads(reloads);
    setIdleSeconds(restored.idleSeconds);
    setBackgroundActive(restored.backgroundActive);
    setCloseToTray(restored.closeToTray);
    setAutoDiscover(restored.autoDiscover);
    setJournalScreenshots(restored.journalScreenshots);
  }

  useEffect(() => {
    let cancelled = false;
    Promise.all([
      // Each says what failed in its own place, so the rest still shows.
      read(api.getTrackingDiagnostics()),
      read(api.listBackupSnapshots()),
      read(api.getAppVersion()),
      CAN.runInBackground ? read(api.trayStatus()) : NO_TRAY,
      CAN.runInBackground ? read(loginItem()) : NO_LOGIN_ITEM,
      read(api.getAutoBackupFolder()),
    ])
      .then(([nextDiagnostics, nextSnapshots, version, tray, nextLoginItem, backupFolder]) => {
        if (cancelled) return;
        setTray(tray);
        setBackups({
          autoBackup: initial.autoBackup,
          folder: backupFolder.value ?? "",
          snapshots: nextSnapshots.value ?? [],
          folderError: backupFolder.error,
          snapshotsError: nextSnapshots.error,
        });
        setStartsAtLogin(nextLoginItem);
        setDiagnostics(nextDiagnostics);
        setAppVersion(version);
      })
      .catch((loadError) => {
        if (!cancelled) setError(describeError(loadError));
      })
      .finally(() => {
        if (!cancelled) setLoaded(true);
      });
    return () => {
      cancelled = true;
    };
  }, [initial.autoBackup]);

  /** Saves an idle time, and puts the saved one back in the field when that fails. */
  const saveIdle = useCallback(
    (seconds: number) => {
      save(SETTINGS.idleThreshold, seconds)
        .then(() => {
          savedIdle.current = seconds;
          setTrackingError(null);
        })
        .catch((saveError) => {
          // Logged too, as a page that closed meanwhile shows nothing.
          logFailure("saving the idle time")(saveError);
          // A newer change still waiting stays in the field.
          if (!pendingIdle.current) setIdleSeconds(savedIdle.current);
          setTrackingError(describeError(saveError));
        });
    },
    [save],
  );

  // A change still waiting when the window hides, as closing it to the
  // tray does, or when the page closes is saved right away.
  useEffect(() => {
    const saveWaiting = () => {
      const pending = pendingIdle.current;
      if (!pending) return;
      pendingIdle.current = null;
      window.clearTimeout(pending.timer);
      saveIdle(pending.seconds);
    };
    const onHidden = () => {
      if (document.visibilityState === "hidden") saveWaiting();
    };
    document.addEventListener("visibilitychange", onHidden);
    return () => {
      document.removeEventListener("visibilitychange", onHidden);
      saveWaiting();
    };
  }, [saveIdle]);

  /** Saves the idle time shortly after the last change, so stepping through values saves once. */
  function changeIdle(next: number) {
    setIdleSeconds(next);
    if (pendingIdle.current) window.clearTimeout(pendingIdle.current.timer);
    const timer = window.setTimeout(() => {
      pendingIdle.current = null;
      saveIdle(next);
    }, IDLE_SAVE_DELAY_MS);
    pendingIdle.current = { seconds: next, timer };
  }

  /** Shows a switch's new state at once and turns it back when saving fails, which its section says. */
  async function toggle(
    set: (value: boolean) => void,
    next: boolean,
    save: () => Promise<unknown>,
    sayFailed: (message: string | null) => void,
  ) {
    set(next);
    sayFailed(null);
    try {
      await save();
    } catch (saveError) {
      set(!next);
      sayFailed(describeError(saveError));
    }
  }
  const saveSetting = (setting: SettingSpec<boolean>, next: boolean) => () => save(setting, next);

  useScrollToAnchor(loaded);
  // A request from the palette runs once the page is there, also when
  // Settings is open already, then leaves the address, so going back does
  // not run it again. Backups and exports start in their own sections.
  useEffect(() => {
    if (!intent) return;
    const timer = setTimeout(() => {
      if (intent === "whats-new") setShowingWhatsNew(true);
      setParams(
        (next) => {
          next.delete("do");
          return next;
        },
        { replace: true },
      );
    });
    return () => clearTimeout(timer);
    // Once per request.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [intent]);

  // The changes of this version, for What's new under About.
  useEffect(() => {
    if (!appVersion?.value) return;
    let cancelled = false;
    loadReleaseNotes(appVersion.value)
      .then((notes) => {
        if (!cancelled) setRelease(notes);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [appVersion]);

  if (!loaded) return null;

  const hidden = summaries.filter((summary) => summary.game.is_hidden);

  async function showInLibrary(gameId: string) {
    setHiddenError(null);
    try {
      await api.updateGame(gameId, { is_hidden: false });
      await refresh();
    } catch (showError) {
      setHiddenError(describeError(showError));
    }
  }

  /** Reads how Vaultime tracks again, after it failed. */
  async function readDiagnostics() {
    setDiagnostics(await read(api.getTrackingDiagnostics()));
  }

  const platform = platformName(tracking?.platform ?? "", "this system");
  const pollSeconds = tracking?.poll_interval_seconds;

  return (
    <div className="pb-16">
      <PageHeader overline={appVersion?.value ? `Vaultime ${appVersion.value}` : "Vaultime"} title="Settings">
        {!CAN.trackLive || !tracking
          ? `Your play leaves this ${DEVICE} only in the backups you make.`
          : tracking.running
            ? `Tracking runs on ${platform}${pollSeconds ? `, checking every ${numberWords(pollSeconds)} seconds` : ""}. Your play leaves this ${DEVICE} only in the backups you make.`
            : "Tracking is stopped. Restart Vaultime to start it again."}
      </PageHeader>

      <div className="px-(--gutter)">
        {error && (
          <Notice tone="warning" className="mt-6">
            {error}
          </Notice>
        )}

        {CAN.trackLive && (
        <PageSection title="Tracking" description="When time counts as active play.">
          <PageRow
            label="Count as idle after"
            htmlFor="idle-minutes"
            hint="Time with no input counts as idle after this."
          >
            <IdleStepper id="idle-minutes" seconds={idleSeconds} onChange={changeIdle} />
          </PageRow>
          <PageRow
            label="Count background games as active"
            htmlFor="background-active"
            hint={`Games behind other windows count while you use the ${DEVICE}.`}
          >
            <Switch
              id="background-active"
              checked={backgroundActive}
              onCheckedChange={(checked) =>
                void toggle(
                  setBackgroundActive,
                  checked,
                  saveSetting(SETTINGS.backgroundActive, checked),
                  setTrackingError,
                )
              }
            />
          </PageRow>
          {trackingError && (
            <Notice tone="warning" className="mt-4">
              {trackingError}
            </Notice>
          )}
        </PageSection>
        )}

        {CAN.runInBackground && (
          <PageSection title="In the background" description="Vaultime counts games only while it runs.">
            <PageRow
              label="Keep tracking when the window is closed"
              htmlFor="close-to-tray"
              hint={
                tray.error === null
                  ? TRAY_HINTS[tray.value]
                  : `Vaultime could not tell whether it shows in the ${TRAY}: ${tray.error}`
              }
            >
              <Switch
                id="close-to-tray"
                checked={closeToTray}
                onCheckedChange={(checked) =>
                  void toggle(setCloseToTray, checked, saveSetting(SETTINGS.closeToTray, checked), setBackgroundError)
                }
              />
            </PageRow>
            <LoginItemRow
              initial={startsAtLogin.value}
              readError={startsAtLogin.error}
              label={tracking?.platform === "windows" ? "Start with Windows" : "Start when you log in"}
              hint={
                // Without the tray's state only what holds either way.
                tray.error !== null
                  ? "Starts without a window, so your first game counts too."
                  : tray.value === "shown"
                    ? `Starts in the ${TRAY}, so your first game counts too.`
                    : "Starts without a window. Start Vaultime again to open it."
              }
              onError={setBackgroundError}
            />
            <PageRow
              label="Look for new games in your launchers"
              htmlFor="auto-discover"
              hint={`Adds the games your launchers newly installed, as Vaultime starts and when one runs, so their play counts. A ${DEVICE} without a game of yours offers them.`}
            >
              <Switch
                id="auto-discover"
                checked={autoDiscover}
                onCheckedChange={(checked) =>
                  void toggle(setAutoDiscover, checked, saveSetting(SETTINGS.autoDiscover, checked), setBackgroundError)
                }
              />
            </PageRow>
            {backgroundError && (
              <Notice tone="warning" className="mt-4">
                {backgroundError}
              </Notice>
            )}
          </PageSection>
        )}

        <AppearanceSection />

        {CAN.sizeWindow && <WindowSection />}

        {CAN.readSteam && (
        <PageSection title="Journal">
          <PageRow
            label="Show Steam screenshots"
            htmlFor="journal-screenshots"
            hint="They show under the session you took them in."
          >
            <Switch
              id="journal-screenshots"
              checked={journalScreenshots}
              onCheckedChange={(checked) =>
                void toggle(
                  setJournalScreenshots,
                  checked,
                  saveSetting(SETTINGS.journalScreenshots, checked),
                  setJournalError,
                )
              }
            />
          </PageRow>
          {journalError && (
            <Notice tone="warning" className="mt-4">
              {journalError}
            </Notice>
          )}
        </PageSection>
        )}

        {hidden.length > 0 && (
          <PageSection title="Hidden games" description="Still tracked and counted, just left out of the library.">
            {hidden.map(({ game }) => (
              <PageRow
                key={game.id}
                label={
                  <Link to={`/library/${game.id}`} className="hover:underline">
                    {game.title}
                  </Link>
                }
              >
                <Button variant="outline" size="sm" onClick={() => void showInLibrary(game.id)}>
                  <Eye className="size-3.5" />
                  Show in library
                  <span className="sr-only"> {game.title}</span>
                </Button>
              </PageRow>
            ))}
            {hiddenError && (
              <Notice tone="warning" className="mt-4">
                {hiddenError}
              </Notice>
            )}
          </PageSection>
        )}

        {CAN.watchPrograms && (
          <>
            <IgnoredSection />

            <EarlierPlaytimeSection />
          </>
        )}

        {CAN.trackLive && (
          <DetectionSection
            diagnostics={tracking}
            readError={diagnostics?.error ?? null}
            onReadAgain={() => void readDiagnostics()}
            platform={platform}
          />
        )}

        {CAN.meetOtherPcs && (
          <>
            <ThisPcSection />

            <OtherPcsSection />
          </>
        )}

        {CAN.saveFiles && (
          <LocalBackupsSection initial={backups} start={intent === "backup"} />
        )}

        {CAN.meetOtherPcs && CAN.useFiles && <SyncFolderSection />}

        {CAN.pairDevices && <PairedDevicesSection />}

        {CAN.cloudBackup && <CloudBackupSection />}

        {CAN.saveFiles && (
          <ExportSection start={intent === "export-csv" ? "csv" : intent === "export-json" ? "json" : null} />
        )}

        {CAN.goOnline && (
          <AboutSection
            version={appVersion?.value ?? null}
            versionError={appVersion?.error ?? null}
            diagnostics={tracking}
            release={release}
            showingWhatsNew={showingWhatsNew}
            onShowWhatsNew={setShowingWhatsNew}
          />
        )}
      </div>
    </div>
  );
}
