// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useRef, useState } from "react";
import { Link, useSearchParams } from "react-router";
import { ExternalLink, Eye, RotateCcw, ScrollText, Sparkles } from "lucide-react";
import { Notice, PageHeader, PageRow, PageSection } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { useLibrary } from "@/features/library/library-context";
import { useSettings, type SettingsState } from "@/features/settings/settings-context";
import { AppearanceSection } from "@/features/settings/AppearanceSection";
import { CloudBackupSection } from "@/features/settings/CloudBackupSection";
import { DetectionSection } from "@/features/settings/DetectionSection";
import { EarlierPlaytimeSection } from "@/features/settings/EarlierPlaytimeSection";
import { ExportSection } from "@/features/settings/ExportSection";
import { IdleStepper } from "@/features/settings/IdleStepper";
import { IgnoredSection } from "@/features/settings/IgnoredSection";
import { LocalBackupsSection } from "@/features/settings/LocalBackupsSection";
import { NoticesDialog } from "@/features/settings/NoticesDialog";
import { UpdatesRow } from "@/features/settings/UpdatesRow";
import { OtherPcsSection } from "@/features/settings/OtherPcsSection";
import { PairedDevicesSection } from "@/features/settings/PairedDevicesSection";
import { SyncFolderSection } from "@/features/settings/SyncFolderSection";
import { ThisPcSection } from "@/features/settings/ThisPcSection";
import { WindowSection } from "@/features/settings/WindowSection";
import { WhatsNewDialog } from "@/features/updates/WhatsNewDialog";
import {
  COPYRIGHT_NOTICE,
  IDLE_SAVE_DELAY_MS,
  VAULTIME_URL,
} from "@/lib/constants";
import { autostartEnabled, CAN, DEVICE, disableAutostart, enableAutostart, MAC, openUrl, relaunch } from "@/lib/platform";
import { SETTINGS, type SettingSpec } from "@/lib/settings";
import * as api from "@/lib/tauri";
import type { BackupSnapshot, TrackingDiagnostics, TrayStatus } from "@/lib/types";
import { describeError, logFailure } from "@/lib/utils";
import { useScrollToAnchor } from "@/lib/anchors";
import { loadReleaseNotes, type Release } from "@/lib/whats-new";
import { numberWords, platformName } from "@/lib/words";

/** Where Vaultime waits while its window is closed: the menu bar on a Mac, the tray elsewhere. */
const TRAY = MAC ? "menu bar" : "tray";

const TRAY_HINTS: Record<TrayStatus, string> = {
  shown: `Vaultime stays in the ${TRAY}. Quit it from its menu there.`,
  hidden: "No tray icons here, so closing minimizes Vaultime.",
  none: "No tray here, so closing quits Vaultime.",
};

const LINKS = [
  { label: "Website", url: VAULTIME_URL },
  { label: "Changelog", url: `${VAULTIME_URL}/changelog.html` },
  { label: "Privacy policy", url: `${VAULTIME_URL}/privacy.html` },
];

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

export function SettingsPage() {
  const { refresh, summaries } = useLibrary();
  const { get, save, reloads } = useSettings();
  // Read once when the page opens, as the switches keep their own state.
  const [initial] = useState(() => switchesFrom(get));
  const [loaded, setLoaded] = useState(false);
  // What the command palette asked for, like ?do=backup, once the page is there.
  const [params, setParams] = useSearchParams();
  const intent = loaded ? params.get("do") : null;
  const [error, setError] = useState<string | null>(null);
  const [idleSeconds, setIdleSeconds] = useState(initial.idleSeconds);
  // The idle time saved last, and a change still waiting to be saved.
  const savedIdle = useRef(initial.idleSeconds);
  const pendingIdle = useRef<{ seconds: number; timer: number } | null>(null);
  // A restore saves another idle time, which a failed change falls back to.
  useEffect(() => {
    savedIdle.current = get(SETTINGS.idleThreshold);
  }, [get]);
  const [backgroundActive, setBackgroundActive] = useState(initial.backgroundActive);
  const [diagnostics, setDiagnostics] = useState<TrackingDiagnostics | null>(null);
  const [backups, setBackups] = useState<{ autoBackup: boolean; folder: string; snapshots: BackupSnapshot[] }>({
    autoBackup: true,
    folder: "",
    snapshots: [],
  });
  const [appVersion, setAppVersion] = useState<string | null>(null);
  const [restartRequired, setRestartRequired] = useState(false);
  const [showingNotices, setShowingNotices] = useState(false);
  const [release, setRelease] = useState<Release | null>(null);
  const [showingWhatsNew, setShowingWhatsNew] = useState(false);
  const [tray, setTray] = useState<TrayStatus>("none");
  const [closeToTray, setCloseToTray] = useState(initial.closeToTray);
  const [autostart, setAutostart] = useState(false);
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
      api.getTrackingDiagnostics(),
      // Optional extras. Failing here must not hide the tracking rules.
      api.listBackupSnapshots().catch((error) => {
        logFailure("listing the backups")(error);
        return [];
      }),
      api.getAppVersion().catch(() => null),
      api.trayStatus().catch((): TrayStatus => "none"),
      autostartEnabled().catch(() => false),
      api.getAutoBackupFolder().catch(() => ""),
    ])
      .then(([nextDiagnostics, nextSnapshots, version, tray, startsAtLogin, backupFolder]) => {
        if (cancelled) return;
        setTray(tray);
        setBackups({ autoBackup: initial.autoBackup, folder: backupFolder, snapshots: nextSnapshots });
        setAutostart(Boolean(startsAtLogin));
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

  // A change still waiting when the page closes is saved right away.
  useEffect(
    () => () => {
      const pending = pendingIdle.current;
      if (!pending) return;
      pendingIdle.current = null;
      window.clearTimeout(pending.timer);
      save(SETTINGS.idleThreshold, pending.seconds).catch(logFailure("saving the idle time"));
    },
    [save],
  );

  /** Saves the idle time shortly after the last change, so stepping through values saves once. */
  function changeIdle(next: number) {
    setIdleSeconds(next);
    if (pendingIdle.current) window.clearTimeout(pendingIdle.current.timer);
    const timer = window.setTimeout(() => {
      pendingIdle.current = null;
      save(SETTINGS.idleThreshold, next)
        .then(() => {
          savedIdle.current = next;
          setError(null);
        })
        .catch((saveError) => {
          // A newer change still waiting stays in the field.
          if (!pendingIdle.current) setIdleSeconds(savedIdle.current);
          setError(describeError(saveError));
        });
    }, IDLE_SAVE_DELAY_MS);
    pendingIdle.current = { seconds: next, timer };
  }

  /** Shows a switch's new state at once and turns it back when saving fails. */
  async function toggle(set: (value: boolean) => void, next: boolean, save: () => Promise<unknown>) {
    set(next);
    try {
      await save();
    } catch (saveError) {
      set(!next);
      setError(describeError(saveError));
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
    if (!appVersion) return;
    let cancelled = false;
    loadReleaseNotes(appVersion)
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
    try {
      await api.updateGame(gameId, { is_hidden: false });
      await refresh();
    } catch (showError) {
      setError(describeError(showError));
    }
  }

  const platform = platformName(diagnostics?.platform ?? "", "this system");
  const pollSeconds = diagnostics?.poll_interval_seconds;

  return (
    <div className="pb-16">
      <PageHeader overline={appVersion ? `Vaultime ${appVersion}` : "Vaultime"} title="Settings">
        {!CAN.trackLive || !diagnostics
          ? `Your play leaves this ${DEVICE} only in the backups you make.`
          : diagnostics.running
            ? `Tracking runs on ${platform}${pollSeconds ? `, checking every ${numberWords(pollSeconds)} seconds` : ""}. Your play leaves this ${DEVICE} only in the backups you make.`
            : "Tracking is stopped. Restart Vaultime to start it again."}
      </PageHeader>

      <div className="px-(--gutter)">
        {error && (
          <Notice tone="warning" className="mt-6">
            {error}
          </Notice>
        )}
        {restartRequired && (
          <Notice className="mt-6">
            Restart Vaultime to continue tracking with the restored history.
            <Button size="sm" onClick={() => relaunch().catch((restartError) => setError(describeError(restartError)))}>
              <RotateCcw className="size-3.5" />
              Restart now
            </Button>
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
                void toggle(setBackgroundActive, checked, saveSetting(SETTINGS.backgroundActive, checked))
              }
            />
          </PageRow>
        </PageSection>
        )}

        {CAN.runInBackground && (
          <PageSection title="In the background" description="Vaultime counts games only while it runs.">
            <PageRow
              label="Keep tracking when the window is closed"
              htmlFor="close-to-tray"
              hint={TRAY_HINTS[tray]}
            >
              <Switch
                id="close-to-tray"
                checked={tray !== "none" && closeToTray}
                disabled={tray === "none"}
                onCheckedChange={(checked) =>
                  void toggle(setCloseToTray, checked, saveSetting(SETTINGS.closeToTray, checked))
                }
              />
            </PageRow>
            <PageRow
              label={diagnostics?.platform === "windows" ? "Start with Windows" : "Start when you log in"}
              htmlFor="autostart"
              hint={
                tray === "shown"
                  ? `Starts in the ${TRAY}, so your first game counts too.`
                  : "Starts without a window. Start Vaultime again to open it."
              }
            >
              <Switch
                id="autostart"
                checked={autostart}
                onCheckedChange={(checked) =>
                  void toggle(setAutostart, checked, () => (checked ? enableAutostart() : disableAutostart()))
                }
              />
            </PageRow>
            <PageRow
              label="Look for new games when Vaultime starts"
              htmlFor="auto-discover"
              hint="Asks about games your launchers newly installed."
            >
              <Switch
                id="auto-discover"
                checked={autoDiscover}
                onCheckedChange={(checked) =>
                  void toggle(setAutoDiscover, checked, saveSetting(SETTINGS.autoDiscover, checked))
                }
              />
            </PageRow>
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
                void toggle(setJournalScreenshots, checked, saveSetting(SETTINGS.journalScreenshots, checked))
              }
            />
          </PageRow>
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
          </PageSection>
        )}

        {CAN.watchPrograms && (
          <>
            <IgnoredSection onError={setError} />

            <EarlierPlaytimeSection onError={setError} />
          </>
        )}

        {CAN.trackLive && <DetectionSection diagnostics={diagnostics} platform={platform} />}

        {CAN.meetOtherPcs && (
          <>
            <ThisPcSection onError={setError} />

            <OtherPcsSection onError={setError} />
          </>
        )}

        {CAN.saveFiles && (
          <LocalBackupsSection
            initial={backups}
            start={intent === "backup"}
            onError={setError}
            onRestartRequired={() => setRestartRequired(true)}
          />
        )}

        {CAN.meetOtherPcs && CAN.useFiles && (
          <SyncFolderSection onError={setError} onRestartRequired={() => setRestartRequired(true)} />
        )}

        {CAN.pairDevices && <PairedDevicesSection onError={setError} />}

        {CAN.cloudBackup && <CloudBackupSection onError={setError} />}

        {CAN.saveFiles && (
          <ExportSection start={intent === "export-csv" ? "csv" : intent === "export-json" ? "json" : null} />
        )}

        {CAN.goOnline && (
          <>
            <PageSection title="About">
              <PageRow label="Version">
                <span className="font-mono">{appVersion ?? "unknown"}</span>
              </PageRow>
              <UpdatesRow />
              <PageRow label="Copyright">{COPYRIGHT_NOTICE}</PageRow>
              <PageRow label="License">GPL 3.0 or later</PageRow>
              <div className="mt-5 flex flex-wrap gap-2">
                {LINKS.map((link) => (
                  <Button key={link.url} variant="outline" size="sm" onClick={() => openUrl(link.url).catch(logFailure(`opening ${link.url}`))}>
                    <ExternalLink className="size-3.5" />
                    {link.label}
                  </Button>
                ))}
                {release && (
                  <Button variant="outline" size="sm" onClick={() => setShowingWhatsNew(true)}>
                    <Sparkles className="size-3.5" />
                    What's new
                  </Button>
                )}
                <Button variant="outline" size="sm" onClick={() => setShowingNotices(true)}>
                  <ScrollText className="size-3.5" />
                  Third-party notices
                </Button>
              </div>
              {showingNotices && <NoticesDialog onClose={() => setShowingNotices(false)} />}
              {release && showingWhatsNew && (
                <WhatsNewDialog
                  release={release}
                  onClose={() => {
                    setShowingWhatsNew(false);
                    // Seen here, the line over the page goes too.
                    save(SETTINGS.whatsNewSeen, release.version).catch(() => {});
                  }}
                />
              )}
            </PageSection>
          </>
        )}
      </div>
    </div>
  );
}
