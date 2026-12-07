// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useState, type ReactNode } from "react";
import { Check, ChevronDown, Gamepad2, ImagePlus, Images, Loader2, Pipette, X } from "lucide-react";
import { PageSection } from "@/components/layout/Page";
import { Cover } from "@/components/media/Cover";
import { Button } from "@/components/ui/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { RadioGroup } from "@/components/ui/radio-group";
import { Slider } from "@/components/ui/slider";
import { useAppearance } from "@/features/appearance/appearance-context";
import { useLibrary } from "@/features/library/library-context";
import { formatOklch, oklchToHex } from "@/lib/color";
import {
  ACCENT_LEVELS,
  ACCENT_WHEEL_STEPS,
  ARTWORK_DIALOG_EXTENSIONS,
  BACKGROUND_BLUR_PX,
  BACKGROUND_DIM_PERCENT,
  GAME_ACCENT,
  TEXT_SIZE_CHOICES_PERCENT,
} from "@/lib/constants";
import { CAN, DEVICE, openFile, PHONE } from "@/lib/platform";
import { radioTabIndex } from "@/lib/radio-group";
import {
  ACCENT_SWATCH_IDS,
  GROUND_IDS,
  accentColor,
  groundColor,
  type AccentSwatch,
  type BackgroundSource,
  type GroundId,
  type ModeChoice,
} from "@/lib/theme";
import { cn, describeError } from "@/lib/utils";

const MODES: { value: ModeChoice; label: string }[] = [
  { value: "dark", label: "Dark" },
  { value: "light", label: "Light" },
  { value: "system", label: "System" },
];

const SOURCES: { value: BackgroundSource; label: string }[] = [
  { value: "game", label: "Your game" },
  { value: "picture", label: "Picture" },
  { value: "none", label: "None" },
];

/** What the picker offers for a background: the types the core reads, on a phone too. */
const PICTURE_FILES = [{ name: "Pictures", extensions: ARTWORK_DIALOG_EXTENSIONS }];

const GROUND_NAMES: Record<GroundId, string> = {
  vault: "Vault",
  graphite: "Graphite",
  midnight: "Midnight",
  moss: "Moss",
  umber: "Umber",
  garnet: "Garnet",
};

const ACCENT_NAMES: Record<AccentSwatch, string> = {
  violet: "Violet",
  blue: "Blue",
  teal: "Teal",
  green: "Green",
  orange: "Orange",
  rose: "Rose",
};

/** A label and hint with the controls below, for choices too wide to sit beside them. */
function StackedRow({ label, hint, children }: { label: string; hint?: ReactNode; children: ReactNode }) {
  return (
    <div className="border-b border-rule py-5 first:pt-0 last:border-b-0">
      <div className="text-row text-text">{label}</div>
      {hint && <p className="mt-1 max-w-[calc(520px*var(--body-growth))] text-ui leading-relaxed text-faint">{hint}</p>}
      <div className="mt-4">{children}</div>
    </div>
  );
}

/** Dark or light, a ground tone, an accent and a background picture. */
export function AppearanceSection() {
  const {
    appearance,
    mode,
    accent,
    gameAccent,
    background,
    backdrop,
    change,
    chooseBackground,
    pickGameBackground,
    clearBackground,
  } = useAppearance();
  const { summaries } = useLibrary();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const withArt = summaries.filter((summary) => summary.cover);
  const picked = summaries.find((summary) => summary.game.id === appearance.game);
  const pickedName = picked ? picked.game.title : "Playing or played last";
  const custom = appearance.accent.startsWith("#");
  const accentLightness = ACCENT_LEVELS[mode].lightness;
  const wheel = Array.from({ length: ACCENT_WHEEL_STEPS + 1 }, (_, step) =>
    formatOklch({ lightness: accentLightness, chroma: accentColor("violet", mode).chroma, hue: (step * 360) / ACCENT_WHEEL_STEPS }),
  );

  async function run(task: () => Promise<void>) {
    try {
      setBusy(true);
      setError(null);
      await task();
    } catch (taskError) {
      setError(describeError(taskError));
    } finally {
      setBusy(false);
    }
  }

  const choosePicture = () =>
    run(async () => {
      const file = await openFile({ title: "Choose a background picture", filters: PICTURE_FILES });
      if (!file) return;
      // The core keeps a copy of its own, so a phone's copy of the file goes once it is read.
      try {
        await chooseBackground(file.path);
      } finally {
        await file.release();
      }
    });

  return (
    <PageSection
      title="Appearance"
      description={`How Vaultime looks on this ${DEVICE}.`}
    >
      <StackedRow label="Mode" hint={`System follows your ${DEVICE}.`}>
        <RadioGroup aria-label="Mode" className="segmented">
          {MODES.map((option, index) => (
            <button
              key={option.value}
              type="button"
              role="radio"
              aria-checked={appearance.mode === option.value}
              tabIndex={radioTabIndex(appearance.mode === option.value, index, true)}
              onClick={() => change({ mode: option.value })}
              className="segment"
            >
              {option.label}
            </button>
          ))}
        </RadioGroup>
      </StackedRow>

      {/* A phone follows the text size of its system. */}
      {!PHONE && (
        <StackedRow label="Text size" hint="Makes the text on every page larger. Pictures and spacing keep their size.">
          <RadioGroup aria-label="Text size" className="segmented">
            {TEXT_SIZE_CHOICES_PERCENT.map((size, index) => (
              <button
                key={size}
                type="button"
                role="radio"
                aria-checked={appearance.textSize === size}
                tabIndex={radioTabIndex(appearance.textSize === size, index, true)}
                onClick={() => change({ textSize: size })}
                className="segment tabular-nums"
              >
                {size} %
              </button>
            ))}
          </RadioGroup>
        </StackedRow>
      )}

      <StackedRow label="Ground" hint="The tone behind the text.">
        <RadioGroup aria-label="Ground" className="grid max-w-[600px] grid-cols-3 gap-x-3 gap-y-4 @min-[800px]:grid-cols-6">
          {GROUND_IDS.map((ground, index) => {
            const tone = (role: Parameters<typeof groundColor>[2]) => formatOklch(groundColor(mode, ground, role));
            const selected = appearance.ground === ground;
            return (
              <button
                key={ground}
                type="button"
                role="radio"
                aria-checked={selected}
                tabIndex={radioTabIndex(selected, index, true)}
                onClick={() => change({ ground })}
                className="group flex min-w-0 flex-col items-start gap-2 rounded-md focus-visible:outline-none"
              >
                <span
                  className={cn(
                    "flex h-14 w-full flex-col justify-end gap-1.5 rounded-md border p-2.5 transition-shadow group-focus-visible:ring-2 group-focus-visible:ring-accent/70",
                    selected && "ring-2 ring-accent ring-offset-2 ring-offset-ink",
                  )}
                  style={{ background: tone("ink"), borderColor: tone("hairline") }}
                >
                  <span className="h-[3px] w-10 rounded-full" style={{ background: tone("text") }} />
                  <span className="flex items-center gap-1.5">
                    <span className="h-[3px] w-6 rounded-full" style={{ background: tone("faint") }} />
                    <span className="size-1.5 rounded-full bg-accent" />
                  </span>
                </span>
                <span className={cn("text-ui", selected ? "text-text" : "text-faint group-hover:text-soft")}>
                  {GROUND_NAMES[ground]}
                </span>
              </button>
            );
          })}
        </RadioGroup>
      </StackedRow>

      <StackedRow label="Accent" hint="The color of active time and buttons, by default from the art of your game.">
        <div className="flex flex-wrap items-center gap-3">
          {/* Four by two where the eight colors do not fit on one line, your own color in the free place of the group. */}
          <div className="grid w-fit grid-cols-4 gap-3 @min-[22rem]:grid-cols-8">
            <RadioGroup
              aria-label="Accent"
              className="col-span-4 col-start-1 row-span-2 row-start-1 grid grid-cols-subgrid grid-rows-subgrid @min-[22rem]:col-span-7 @min-[22rem]:row-span-1"
            >
              <button
                type="button"
                role="radio"
                aria-checked={appearance.accent === GAME_ACCENT}
                tabIndex={radioTabIndex(appearance.accent === GAME_ACCENT, 0, !custom)}
                aria-label="From your game"
                title="From your game"
                onClick={() => change({ accent: GAME_ACCENT })}
                className={cn(
                  "flex size-8 items-center justify-center rounded-full transition-shadow focus-visible:ring-2 focus-visible:ring-accent/70 focus-visible:ring-offset-2 focus-visible:ring-offset-ink focus-visible:outline-none",
                  appearance.accent === GAME_ACCENT && "ring-2 ring-text ring-offset-2 ring-offset-ink",
                )}
                style={{ background: formatOklch(accentColor(gameAccent, mode)) }}
              >
                <Gamepad2 className="size-4 text-accent-ink" strokeWidth={2.2} />
              </button>
              {ACCENT_SWATCH_IDS.map((swatch, swatchIndex) => {
                const index = swatchIndex + 1;
                const selected = appearance.accent === swatch;
                return (
                  <button
                    key={swatch}
                    type="button"
                    role="radio"
                    aria-checked={selected}
                    tabIndex={radioTabIndex(selected, index, !custom)}
                    aria-label={ACCENT_NAMES[swatch]}
                    title={ACCENT_NAMES[swatch]}
                    onClick={() => change({ accent: swatch })}
                    className={cn(
                      "flex size-8 items-center justify-center rounded-full transition-shadow focus-visible:ring-2 focus-visible:ring-accent/70 focus-visible:ring-offset-2 focus-visible:ring-offset-ink focus-visible:outline-none",
                      selected && "ring-2 ring-text ring-offset-2 ring-offset-ink",
                    )}
                    style={{ background: formatOklch(accentColor(swatch, mode)) }}
                  >
                    {selected && <Check className="size-4 text-accent-ink" strokeWidth={2.4} />}
                  </button>
                );
              })}
            </RadioGroup>
            <label
              title="Your own color"
              className={cn(
                "relative col-start-4 row-start-2 flex size-8 cursor-pointer items-center justify-center rounded-full focus-within:ring-2 focus-within:ring-accent/70 focus-within:ring-offset-2 focus-within:ring-offset-ink @min-[22rem]:col-start-8 @min-[22rem]:row-start-1",
                custom && "ring-2 ring-text ring-offset-2 ring-offset-ink",
              )}
              style={{
                background: custom ? formatOklch(accentColor(appearance.accent, mode)) : `conic-gradient(${wheel.join(", ")})`,
              }}
            >
              <input
                type="color"
                aria-label={custom ? `Your own color, ${appearance.accent}, in use` : "Your own color"}
                value={custom ? appearance.accent : oklchToHex(accentColor(accent, mode))}
                onChange={(event) => change({ accent: event.target.value.toLowerCase() }, { gradual: true })}
                className="absolute inset-0 size-full cursor-pointer opacity-0"
              />
              {custom ? (
                <Check className="pointer-events-none size-4 text-accent-ink" strokeWidth={2.4} />
              ) : (
                <Pipette className="pointer-events-none size-3.5 text-ink" strokeWidth={2} />
              )}
            </label>
          </div>
          {custom && <span className="ml-1 font-mono text-ui text-faint">{appearance.accent}</span>}
        </div>
      </StackedRow>

      <StackedRow label="Background" hint="Your game puts the art of what you play behind every page.">
        <div className="strip" data-layout-allow="sideways-scroll -- the backgrounds scroll as a strip where they do not fit">
          <RadioGroup aria-label="Background" className="segmented">
            {SOURCES.map((option, index) => (
              <button
                key={option.value}
                type="button"
                role="radio"
                aria-checked={appearance.source === option.value}
                tabIndex={radioTabIndex(appearance.source === option.value, index, true)}
                onClick={() => change({ source: option.value })}
                className="segment"
              >
                {option.label}
              </button>
            ))}
          </RadioGroup>
        </div>

        {appearance.source === "game" && (
          <div className="mt-5 flex flex-wrap items-center gap-x-4 gap-y-2">
            <DropdownMenu>
              <DropdownMenuTrigger
                render={
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={withArt.length === 0}
                    aria-label={`Game that lights the other pages, ${pickedName}`}
                    className="max-w-full"
                  >
                    {picked ? (
                      <Cover title={picked.game.title} src={picked.cover} variant="tile" className="size-5 text-tick" />
                    ) : (
                      <Gamepad2 className="size-3.5" />
                    )}
                    <span
                      className="max-w-[calc(240px*var(--body-growth))] truncate"
                      data-layout-allow="truncated-control -- a long title, or the default at the largest text on the smallest phone, shortens with an ellipsis"
                    >
                      {pickedName}
                    </span>
                    <ChevronDown className="size-3.5 text-faint" />
                  </Button>
                }
              />
              <DropdownMenuContent align="start" className="w-[calc(16rem*var(--body-growth))]">
                <DropdownMenuItem onClick={() => change({ game: null })}>
                  <Gamepad2 className="size-4" />
                  <span>Playing or played last</span>
                </DropdownMenuItem>
                {withArt.map((summary) => (
                  <DropdownMenuItem key={summary.game.id} onClick={() => change({ game: summary.game.id })}>
                    <Cover title={summary.game.title} src={summary.cover} variant="tile" className="size-7 shrink-0 text-xs" />
                    <span className="min-w-0 [overflow-wrap:anywhere]">{summary.game.title}</span>
                  </DropdownMenuItem>
                ))}
              </DropdownMenuContent>
            </DropdownMenu>
            <span className="text-ui text-faint">Game pages show their own.</span>
          </div>
        )}

        {appearance.source === "picture" && (
          <div className="mt-5 flex flex-wrap items-center gap-5">
            {background && (
              <span className="relative h-[90px] w-[144px] overflow-hidden rounded-md border border-hairline">
                <img src={background} alt="" className="size-full object-cover" />
                <span className="absolute inset-0 bg-ink" style={{ opacity: appearance.dim / 100 }} />
                <span className="absolute inset-x-3 bottom-3 h-[3px] w-12 rounded-full bg-text" />
              </span>
            )}
            {/* A whole touch high on a touch screen, so the touch boxes of buttons that wrap keep apart. */}
            <div className="flex flex-wrap gap-2">
              {CAN.saveFiles && (
                <Button variant="outline" size="sm" className="pointer-coarse:h-12" onClick={() => void choosePicture()} disabled={busy}>
                  {busy ? <Loader2 className="size-3.5 animate-spin" /> : <ImagePlus className="size-3.5" />}
                  Choose a picture
                </Button>
              )}
              <DropdownMenu>
                <DropdownMenuTrigger
                  render={
                    <Button variant="outline" size="sm" className="pointer-coarse:h-12" disabled={busy || withArt.length === 0}>
                      <Images className="size-3.5" />
                      Use a game's art
                    </Button>
                  }
                />
                <DropdownMenuContent align="start" className="w-[calc(16rem*var(--body-growth))]">
                  {withArt.map((summary) => (
                    <DropdownMenuItem
                      key={summary.game.id}
                      onClick={() => void run(() => pickGameBackground(summary.game.id))}
                    >
                      <Cover title={summary.game.title} src={summary.cover} variant="tile" className="size-7 shrink-0 text-xs" />
                      <span className="min-w-0 [overflow-wrap:anywhere]">{summary.game.title}</span>
                    </DropdownMenuItem>
                  ))}
                </DropdownMenuContent>
              </DropdownMenu>
              {background && (
                <Button variant="ghost" size="sm" className="pointer-coarse:h-12" onClick={() => void run(clearBackground)} disabled={busy}>
                  <X className="size-3.5" />
                  Remove
                </Button>
              )}
            </div>
          </div>
        )}

        {backdrop && (
          <div className="mt-6 grid max-w-[520px] gap-5">
            {/* The source is saved along, so a start never takes these for a dim and blur of an earlier version. */}
            <SliderRow label="Dim" value={`${appearance.dim} %`} hint="Art that would hide the text is dimmed a little more.">
              <Slider
                label="Dim"
                value={appearance.dim}
                min={BACKGROUND_DIM_PERCENT.min}
                max={BACKGROUND_DIM_PERCENT.max}
                valueText={(value) => `${value} percent`}
                onChange={(dim) => change({ dim, source: appearance.source }, { gradual: true })}
              />
            </SliderRow>
            <SliderRow label="Blur" value={`${appearance.blur} px`} hint="Softens it behind the text.">
              <Slider
                label="Blur"
                value={appearance.blur}
                min={BACKGROUND_BLUR_PX.min}
                max={BACKGROUND_BLUR_PX.max}
                valueText={(value) => `${value} pixels`}
                onChange={(blur) => change({ blur, source: appearance.source }, { gradual: true })}
              />
            </SliderRow>
          </div>
        )}

        {error && (
          <p role="alert" className="mt-3 text-ui text-amber [overflow-wrap:anywhere]">
            {error}
          </p>
        )}
      </StackedRow>
    </PageSection>
  );
}

function SliderRow({ label, value, hint, children }: { label: string; value: string; hint: string; children: ReactNode }) {
  return (
    <div>
      <div className="flex items-baseline justify-between gap-4">
        <span className="label-small">{label}</span>
        <span className="text-ui text-soft tabular-nums">{value}</span>
      </div>
      <div className="mt-1.5">{children}</div>
      <p className="mt-1 text-xs text-faint">{hint}</p>
    </div>
  );
}
