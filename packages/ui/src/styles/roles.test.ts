import { readFileSync } from "node:fs";
import { join } from "node:path";
import Color from "colorjs.io";
import { expect, test } from "vitest";

type Theme = "dark" | "light";
type Tone = "error" | "warn";
type Ground = "editor" | "sidebar" | "card";
type Band = `${Tone} band on ${Ground}` | `hovered ${Tone} band on ${Ground}`;
type Surface = "shell" | Ground | "popover" | "selected" | Band;

const THEMES: readonly Theme[] = ["dark", "light"];
const ROLES = ["strong", "content", "support", "quiet"] as const;
const TONES: readonly Tone[] = ["error", "warn"];
const GROUNDS: readonly Ground[] = ["editor", "sidebar", "card"];
const BANDS: readonly Band[] = GROUNDS.flatMap((ground) =>
  TONES.flatMap((tone): Band[] => [
    `${tone} band on ${ground}`,
    `hovered ${tone} band on ${ground}`,
  ]),
);
const SURFACES: readonly Surface[] = [
  "shell",
  ...GROUNDS,
  "popover",
  "selected",
  ...BANDS,
];
const TONE_TEXT: Record<Tone, string> = {
  error: "error",
  warn: "warn-foreground",
};

const read = (file: string) =>
  readFileSync(join(import.meta.dirname, file), "utf8");
const withoutComments = (css: string) => css.replace(/\/\*[\s\S]*?\*\//g, "");
const themeCss = read("theme.css");

function declarations(body: string | undefined) {
  if (body === undefined) throw new Error("a style block is missing");
  const found = new Map<string, string>();
  for (const [, name, value] of body.matchAll(/--([\w-]+):\s*([^;]+);/g)) {
    if (name !== undefined && value !== undefined) {
      found.set(name, value.trim().replace(/\s+/g, " "));
    }
  }
  return found;
}

const block = (selector: RegExp) =>
  declarations(
    new RegExp(`^${selector.source} \\{([\\s\\S]*?)^\\}`, "m").exec(
      withoutComments(themeCss),
    )?.[1],
  );
const tokens: Record<Theme, Map<string, string>> = {
  light: block(/:root/),
  dark: block(/\.dark/),
};
const underTint = declarations(
  /\[aria-selected="true"\],\s*\[data-cursor\],\s*\[data-tone\]\s*\{([^}]*)\}/.exec(
    withoutComments(read("index.css")),
  )?.[1],
);

const toneRule = (tone: Tone) =>
  declarations(
    new RegExp(String.raw`\[data-tone="${tone}"\]\s*\{([^}]*)\}`).exec(
      withoutComments(read("index.css")),
    )?.[1],
  );

const COLOUR = String.raw`(?:var\(--[\w-]+\)|oklch\([^)]*\)|transparent)`;
const REFERENCE = /^var\(--([\w-]+)\)$/;
const MIX = new RegExp(
  String.raw`^color-mix\(in oklab, (${COLOUR}) (\d+)%, (${COLOUR})\)$`,
);

function colour(
  value: string,
  theme: Theme,
  local?: Map<string, string>,
): Color {
  const reference = REFERENCE.exec(value);
  if (reference?.[1]) {
    const name = reference[1];
    const found =
      local?.get(name) ??
      (theme === "dark" ? tokens.dark.get(name) : undefined) ??
      tokens.light.get(name);
    if (found === undefined) throw new Error(`no token --${name}`);
    return colour(found, theme, local);
  }
  const mix = MIX.exec(value);
  if (mix?.[1] && mix[2] && mix[3]) {
    return Color.mix(
      colour(mix[1], theme, local),
      colour(mix[3], theme, local),
      1 - Number(mix[2]) / 100,
      { space: "oklab", premultiplied: true },
    );
  }
  return new Color(value);
}

const channel = (value: number | null) =>
  Math.round(Math.min(Math.max(value ?? 0, 0), 1) * 255) / 255;

const eightBit = (colour: Color) => {
  const [r, g, b] = colour.to("srgb").coords;
  return new Color("srgb", [channel(r), channel(g), channel(b)]);
};

function over(top: Color, base: Color) {
  const [r, g, b] = top.to("srgb").coords;
  const [br, bg, bb] = base.to("srgb").coords;
  const mixed = (above: number | null, below: number | null) =>
    (above ?? 0) * top.alpha + (below ?? 0) * (1 - top.alpha);
  return eightBit(
    new Color("srgb", [mixed(r, br), mixed(g, bg), mixed(b, bb)]),
  );
}

const BAND = /^(hovered )?(error|warn) band on (editor|sidebar|card)$/;

function surface(name: Surface, theme: Theme): Color {
  if (name === "selected") {
    return over(colour("var(--selected)", theme), surface("editor", theme));
  }
  const band = BAND.exec(name);
  if (band?.[2] && band[3]) {
    const tint = toneRule(band[2] as Tone).get("band");
    if (tint === undefined) throw new Error(`no band for a ${band[2]} row`);
    const resting = over(
      colour(tint, theme),
      surface(band[3] as Ground, theme),
    );
    return band[1] ? over(colour("var(--row-hover)", theme), resting) : resting;
  }
  return eightBit(colour(`var(--${name})`, theme));
}

const tinted = (on: Surface) => on === "selected" || BAND.test(on);

const role = (name: (typeof ROLES)[number], theme: Theme, on: Surface) =>
  eightBit(colour(`var(--${name})`, theme, tinted(on) ? underTint : undefined));

const ratio = (name: (typeof ROLES)[number], theme: Theme, on: Surface) =>
  surface(on, theme).contrast(role(name, theme, on), "WCAG21");
const lightness = (name: (typeof ROLES)[number], theme: Theme, on: Surface) =>
  Math.abs(surface(on, theme).contrast(role(name, theme, on), "APCA"));

test.each(THEMES)(
  "%s: every role reads at 4.5:1 or more on the shell, the editor, the side bar, a card, a popover, a selected row and a problem row's band on the editor, the side bar and a card, at rest and hovered",
  (theme) => {
    const short = SURFACES.flatMap((on) =>
      ROLES.map((name) => ({ name, on, ratio: ratio(name, theme, on) })),
    )
      .filter((reading) => reading.ratio < 4.5)
      .map(({ name, on, ratio }) => `${name} on ${on}: ${ratio.toFixed(2)}`);
    expect(short).toEqual([]);
  },
);

const PINNED_SHORT_TONED: Record<Theme, readonly string[]> = {
  dark: [],
  light: ["error text on hovered error band on sidebar: 4.46"],
};

test.each(THEMES)(
  "%s: text in a tone reads at 4.5:1 or more on its own band on the editor, the side bar and a card, at rest and hovered, and on a selected row, but for the pair pinned above",
  (theme) => {
    const short = TONES.flatMap((tone) =>
      [...BANDS.filter((on) => BAND.exec(on)?.[2] === tone), "selected"].map(
        (on) => ({
          tone,
          on,
          ratio: surface(on as Surface, theme).contrast(
            eightBit(colour(`var(--${TONE_TEXT[tone]})`, theme)),
            "WCAG21",
          ),
        }),
      ),
    )
      .filter((reading) => reading.ratio < 4.5)
      .map(
        ({ tone, on, ratio }) => `${tone} text on ${on}: ${ratio.toFixed(2)}`,
      );
    expect(short).toEqual(PINNED_SHORT_TONED[theme]);
  },
);

test("a row's tone sets its own band and edge", () => {
  expect(
    Object.fromEntries(
      TONES.map((tone) => [
        tone,
        [toneRule(tone).get("band"), toneRule(tone).get("edge")],
      ]),
    ),
  ).toEqual({
    error: ["var(--band-error)", "var(--error)"],
    warn: ["var(--band-warn)", "var(--warn)"],
  });
});

test("the comment over the roles states the contrast the colours give, to the precision it states", () => {
  const columns = [
    ["dark", "shell"],
    ["dark", "editor"],
    ["light", "shell"],
    ["light", "editor"],
  ] as const;
  const claimed = Object.fromEntries(
    ROLES.map((name) => {
      const row = new RegExp(
        String.raw`^\s*${name}\s+((?:\d+\.\d / \d+\s*){4})$`,
        "m",
      ).exec(themeCss)?.[1];
      return [
        name,
        [...(row ?? "").matchAll(/(\d+\.\d) \/ (\d+)/g)].map(
          ([, shown, lc]) => `${shown} / ${lc}`,
        ),
      ];
    }),
  );
  const actual = Object.fromEntries(
    ROLES.map((name) => [
      name,
      columns.map(
        ([theme, on]) =>
          `${ratio(name, theme, on).toFixed(1)} / ${String(Math.round(lightness(name, theme, on)))}`,
      ),
    ]),
  );
  expect(claimed).toEqual(actual);
});

const WELLED: readonly Surface[] = ["shell", "editor", "card", "popover"];
const OVERLAY_DIFFERS = 1.1;

function classOf(file: string, pattern: RegExp) {
  const found = pattern.exec(read(file))?.[1];
  if (found === undefined)
    throw new Error(`${file} has nothing like ${pattern}`);
  return found;
}
const keycapFill = classOf("../components/kbd.tsx", /\bbg-([\w-]+)/);
const pressedText = classOf(
  "../components/segmented.tsx",
  /aria-pressed:text-([\w-]+)/,
);
const hoveredText = classOf(
  "../components/segmented.tsx",
  /hover:text-([\w-]+)/,
);
const restFill = classOf("../components/trigger.tsx", /\bbg-([\w-]+)/);
const hoverFill = classOf("../components/trigger.tsx", /hover:bg-([\w-]+)/);
const openFill = classOf(
  "../components/trigger.tsx",
  /data-\[state=open\]:bg-([\w-]+)/,
);
const triggerFills = [restFill, hoverFill, openFill];
const TRIGGER_TEXTS = ["content", "support", "error", "warn-foreground"];
const WELL_TEXTS = [
  ...new Set([pressedText, "content", "support", "error", "warn-foreground"]),
];

interface Reading {
  readonly what: string;
  readonly value: number;
  readonly least: number;
}

const reading = (what: string, value: number, least: number): Reading => ({
  what,
  value,
  least,
});
const unmet = (readings: readonly Reading[]) =>
  readings
    .filter(({ value, least }) => value < least)
    .map(({ what, value }) => `${what}: ${value.toFixed(2)}`);
const textOn = (name: string, theme: Theme, under: Color) =>
  under.contrast(eightBit(colour(`var(--${name})`, theme)), "WCAG21");

function overlays(theme: Theme, on: Surface) {
  const well = over(colour("var(--well)", theme), surface(on, theme));
  return { well, plate: over(colour("var(--plate)", theme), well) };
}

test.each(THEMES)(
  "%s: a field's well differs from the shell, the editor, a card and a popover, and the typed text and the placeholder read on it at 4.5:1 or more",
  (theme) => {
    const found = WELLED.flatMap((on) => {
      const { well } = overlays(theme, on);
      return [
        reading(
          `the well against ${on}`,
          surface(on, theme).contrast(well, "WCAG21"),
          OVERLAY_DIFFERS,
        ),
        reading(
          `content on the well on ${on}`,
          textOn("content", theme, well),
          4.5,
        ),
        reading(
          `support on the well on ${on}`,
          textOn("support", theme, well),
          4.5,
        ),
      ];
    });
    expect(unmet(found)).toEqual([]);
  },
);

const HOVER_STEP = 1.05;

test.each(THEMES)(
  "%s: a trigger's hovered fill lies at least a step from its well, and its open fill no nearer than the hovered one, over the shell, the editor, a card and a popover",
  (theme) => {
    const found = WELLED.flatMap((on) => {
      const fill = (name: string) =>
        over(colour(`var(--${name})`, theme), surface(on, theme));
      const step = (name: string) =>
        fill(restFill).contrast(fill(name), "WCAG21");
      return [
        reading(
          `${hoverFill} against ${restFill} on ${on}`,
          step(hoverFill),
          HOVER_STEP,
        ),
        reading(
          `${openFill} against ${restFill} on ${on}`,
          step(openFill),
          step(hoverFill),
        ),
      ];
    });
    expect(unmet(found)).toEqual([]);
  },
);

test.each(THEMES)(
  "%s: a trigger's text and its icon read at 4.5:1 or more on each fill it takes, at rest, hovered and open, over the shell, the editor, a card and a popover",
  (theme) => {
    const found = WELLED.flatMap((on) =>
      triggerFills.flatMap((fill) => {
        const under = over(colour(`var(--${fill})`, theme), surface(on, theme));
        return TRIGGER_TEXTS.map((name) =>
          reading(
            `${name} on ${fill} on ${on}`,
            textOn(name, theme, under),
            4.5,
          ),
        );
      }),
    );
    expect(unmet(found)).toEqual([]);
  },
);

const FIELD = "../components/search-field.tsx";

test("a search field rests on a trigger's fill and hovers to a trigger's hovered fill", () => {
  expect([
    classOf(FIELD, /\bbg-([\w-]+)/),
    classOf(FIELD, /hover:bg-([\w-]+)/),
  ]).toEqual([restFill, hoverFill]);
});

test.each(THEMES)(
  "%s: a search field's typed text, placeholder and icon read at 4.5:1 or more on its well and its hovered fill, over the shell, the editor, a card and a popover",
  (theme) => {
    const fills = [
      classOf(FIELD, /\bbg-([\w-]+)/),
      classOf(FIELD, /hover:bg-([\w-]+)/),
    ];
    const texts = [
      classOf(FIELD, /bg-transparent text-([\w-]+)/),
      classOf(FIELD, /placeholder:text-([\w-]+)/),
      classOf(FIELD, /px-2 text-xs text-([\w-]+)/),
    ];
    const found = WELLED.flatMap((on) =>
      fills.flatMap((fill) => {
        const under = over(colour(`var(--${fill})`, theme), surface(on, theme));
        return texts.map((name) =>
          reading(
            `${name} on ${fill} on ${on}`,
            textOn(name, theme, under),
            4.5,
          ),
        );
      }),
    );
    expect(unmet(found)).toEqual([]);
  },
);

const SELECTED_STEP = 1.1;
const fillOn = (name: string, theme: Theme, on: Surface) =>
  over(colour(`var(--${name})`, theme), surface(on, theme));

test.each(THEMES)("%s: the selected row's fill takes no brand", (theme) => {
  expect(tokens[theme].get("selected")).not.toContain("brand");
  expect(colour("var(--selected)", theme).to("oklch").coords[1]).toBe(0);
  expect(tokens[theme].get("selected-unfocused")).not.toContain("brand");
});

const stepOver = (fill: Color, other: Color, theme: Theme) => {
  const ratio = fill.contrast(other, "WCAG21");
  const further =
    theme === "light"
      ? fill.luminance < other.luminance
      : fill.luminance > other.luminance;
  return further ? ratio : -ratio;
};

test.each(THEMES)(
  "%s: the selected fill lies at least a step over the active and the hovered fill, and the unfocused selection at least a step under it, in the direction the theme's fills move from the surface, over the shell, the editor, a card and a popover",
  (theme) => {
    const found = WELLED.flatMap((on) => {
      const selected = fillOn("selected", theme, on);
      const beyond = (name: string) =>
        stepOver(selected, fillOn(name, theme, on), theme);
      return [
        reading(
          `selected over row-active on ${on}`,
          beyond("row-active"),
          SELECTED_STEP,
        ),
        reading(
          `selected over row-hover on ${on}`,
          beyond("row-hover"),
          SELECTED_STEP,
        ),
        reading(
          `selected over selected-unfocused on ${on}`,
          beyond("selected-unfocused"),
          HOVER_STEP,
        ),
      ];
    });
    expect(unmet(found)).toEqual([]);
  },
);

const SELECTION_APART: Record<Theme, number> = { light: 1.088, dark: 1.263 };

test.each(THEMES)(
  "%s: the text on the brand's fill reads at 4.5:1 or more, and the fill stands at 3:1 or more off the editor, the shell and a popover",
  (theme) => {
    const fill = eightBit(colour("var(--brand-fill)", theme));
    const found = [
      reading(
        "brand-foreground on brand-fill",
        textOn("brand-foreground", theme, fill),
        4.5,
      ),
      ...(["editor", "shell", "popover"] as const).map((on) =>
        reading(
          `brand-fill against ${on}`,
          surface(on, theme).contrast(fill, "WCAG21"),
          NON_TEXT,
        ),
      ),
    ];
    expect(unmet(found)).toEqual([]);
  },
);

test.each(THEMES)(
  "%s: the editor's text selection stands apart from the highlight of its other occurrences by the brand tint's step, in the direction of the theme's fills, and the content and support roles read at 4.5:1 on it",
  (theme) => {
    const selection = fillOn("selection", theme, "editor");
    const found = [
      reading(
        "selection over row-active on editor",
        stepOver(selection, fillOn("row-active", theme, "editor"), theme),
        SELECTION_APART[theme],
      ),
      ...(["content", "support"] as const).map((name) =>
        reading(
          `${name} on selection on editor`,
          textOn(name, theme, selection),
          4.5,
        ),
      ),
    ];
    expect(unmet(found)).toEqual([]);
  },
);

test.each(THEMES)(
  "%s: every role reads at 4.5:1 or more on the selected fill over the shell, a card and a popover, as it does over the editor",
  (theme) => {
    const found = ["shell", "card", "popover"].flatMap((on) => {
      const selected = fillOn("selected", theme, on as Surface);
      return ROLES.map((name) =>
        reading(
          `${name} on selected on ${on}`,
          selected.contrast(
            eightBit(colour(`var(--${name})`, theme, underTint)),
            "WCAG21",
          ),
          4.5,
        ),
      );
    });
    expect(unmet(found)).toEqual([]);
  },
);

const LINK = "../components/link-button.tsx";
const linkText = classOf(LINK, /\btext-(strong|content|support|quiet)\b/);
const linkRule = classOf(LINK, /\bdecoration-(strong|content|support|quiet)\b/);
const linkHover = classOf(
  LINK,
  /\bhover:decoration-(strong|content|support|quiet)\b/,
);
const NON_TEXT = 3;

test("a link is content text underlined in the quiet role, which takes the content's colour on hover", () => {
  expect([linkText, linkRule, linkHover]).toEqual([
    "content",
    "quiet",
    "content",
  ]);
});

test.each(THEMES)(
  "%s: a link's text reads at 4.5:1 or more and its underline at 3:1 or more, at rest and hovered, on every surface it sits on",
  (theme) => {
    const found = SURFACES.flatMap((on) => [
      reading(
        `${linkText} text on ${on}`,
        ratio(linkText as (typeof ROLES)[number], theme, on),
        4.5,
      ),
      ...[linkRule, linkHover].map((name) =>
        reading(
          `${name} underline on ${on}`,
          ratio(name as (typeof ROLES)[number], theme, on),
          NON_TEXT,
        ),
      ),
    ]);
    expect(unmet(found)).toEqual([]);
  },
);

const SHARES = "../components/shares.tsx";
const UNDER_SHARES: readonly Surface[] = [
  "editor",
  "selected",
  ...BANDS.filter((on) => BAND.exec(on)?.[3] === "editor"),
];

function shareFill(tone: string) {
  const fill = classOf(
    SHARES,
    new RegExp(String.raw`^\s*${tone}: "([^"]+)"`, "m"),
  );
  const found = /^bg-([\w-]+?)(?:\/(\d+))?$|var\(--([\w-]+)\)/.exec(fill);
  const token = found?.[1] ?? found?.[3];
  if (token === undefined) throw new Error(`no token in ${fill}`);
  return { token, alpha: Number(found?.[2] ?? 100) / 100 };
}

test.each(THEMES)(
  "%s: each fill of the shares of a count stands at 3:1 or more off a row, a problem row's band and a selected row, hovered and unfocused too",
  (theme) => {
    const hosts = [
      ...UNDER_SHARES.map(
        (on) => [on, surface(on, theme), tinted(on)] as const,
      ),
      ...(
        [
          ["a hovered row", "row-hover", false],
          ["an unfocused selection", "selected-unfocused", true],
        ] as const
      ).map(
        ([what, fill, tint]) =>
          [what, fillOn(fill, theme, "editor"), tint] as const,
      ),
    ];
    const found = ["error", "warn", "ok", "idle"].flatMap((tone) => {
      const { token, alpha } = shareFill(tone);
      return hosts.map(([what, host, tint]) => {
        const fill = colour(
          `var(--${token})`,
          theme,
          tint ? underTint : undefined,
        );
        fill.alpha *= alpha;
        return reading(
          `${tone} on ${what}`,
          host.contrast(over(fill, host), "WCAG21"),
          NON_TEXT,
        );
      });
    });
    expect(unmet(found)).toEqual([]);
  },
);

const UNDER_A_KEYCAP = [
  "well",
  "well-hover",
  "row-hover",
  "row-active",
] as const;

test.each(THEMES)(
  "%s: a keycap differs from what it sits on, and its text reads at 4.5:1 or more, on a surface, in a well, over a hovered button, in a hovered field or a selected row, and in a hovered outline button",
  (theme) => {
    const keycap = colour(`var(--${keycapFill})`, theme);
    const hosts: readonly (readonly [string, Color])[] = [
      ...WELLED.flatMap((on) =>
        [undefined, ...UNDER_A_KEYCAP].map(
          (fill) =>
            [
              `${fill ?? "bare"} on ${on}`,
              fill === undefined
                ? surface(on, theme)
                : over(colour(`var(--${fill})`, theme), surface(on, theme)),
            ] as const,
        ),
      ),
      ["a hovered outline button", eightBit(colour("var(--accent)", theme))],
    ];
    const found = hosts.flatMap(([what, host]) => {
      const chip = over(keycap, host);
      return [
        reading(
          `a keycap against ${what}`,
          host.contrast(chip, "WCAG21"),
          OVERLAY_DIFFERS,
        ),
        reading(
          `support on a keycap on ${what}`,
          textOn("support", theme, chip),
          4.5,
        ),
      ];
    });
    expect(unmet(found)).toEqual([]);
  },
);

test.each(THEMES)(
  "%s: the pressed plate differs from the track, and the pressed text, support, content and the error and warning tones read at 4.5:1 or more on both, over the shell, the editor, a card and a popover",
  (theme) => {
    const found = WELLED.flatMap((on) => {
      const { well, plate } = overlays(theme, on);
      return [
        reading(
          `the plate against the track on ${on}`,
          plate.contrast(well, "WCAG21"),
          OVERLAY_DIFFERS,
        ),
        ...WELL_TEXTS.flatMap((name) => [
          reading(
            `${name} on the track on ${on}`,
            textOn(name, theme, well),
            4.5,
          ),
          reading(
            `${name} on the plate on ${on}`,
            textOn(name, theme, plate),
            4.5,
          ),
        ]),
      ];
    });
    expect(unmet(found)).toEqual([]);
  },
);

test.each(THEMES)(
  "%s: the pressed text reads brighter than a hovered neighbour's, on the shell, the editor, a card and a popover",
  (theme) => {
    const found = WELLED.map((on) => {
      const { well, plate } = overlays(theme, on);
      return reading(
        `${pressedText} on the plate on ${on}, against ${hoveredText} on the track`,
        textOn(pressedText, theme, plate),
        textOn(hoveredText, theme, well),
      );
    });
    expect(unmet(found)).toEqual([]);
  },
);

test.each(THEMES)(
  "%s: strong, content, support and quiet fall in lightness contrast on the editor",
  (theme) => {
    const contrast = ROLES.map((name) => lightness(name, theme, "editor"));
    expect(contrast).toEqual([...contrast].sort((a, b) => b - a));
    expect(new Set(contrast).size).toBe(ROLES.length);
  },
);

const TINTED = [
  ["banner", "../components/banner.tsx"],
  ["callout", "../components/callout.tsx"],
] as const;
const CODE_ROLES = [
  classOf(
    "../components/error-details.tsx",
    /<code className="[^"]*\btext-(strong|content|support|quiet)\b/,
  ),
  classOf(
    "../components/error-details.tsx",
    /\btext-(strong|content|support|quiet) underline-offset-2/,
  ),
];

function tintsOf(file: string) {
  const block = /const TINT = \{([\s\S]*?)\} as const/.exec(read(file))?.[1];
  if (block === undefined) throw new Error(`${file} has no TINT`);
  return [...block.matchAll(/(\w+):\s*"bg-([\w-]+)\/(\d+)/g)].map(
    ([, tone, token, alpha]) => ({
      tone: tone ?? "",
      token: token ?? "",
      alpha: Number(alpha) / 100,
    }),
  );
}

test.each(TINTED)(
  "a %s marks its tint, so that the quiet role reads as support on it",
  (_, file) => {
    expect(read(file)).toContain("data-tone={tone}");
  },
);

test.each(THEMES)(
  "%s: the code of an error and its Copy details read at 4.5:1 or more on the tints of a banner and a callout, over the shell, the editor, the side bar, a card and a popover",
  (theme) => {
    const found = TINTED.flatMap(([what, file]) =>
      tintsOf(file).flatMap(({ tone, token, alpha }) =>
        ["shell", ...GROUNDS, "card", "popover"].flatMap((on) => {
          const tint = colour(`var(--${token})`, theme);
          tint.alpha = alpha;
          const under = over(tint, surface(on as Surface, theme));
          return CODE_ROLES.map((name) =>
            reading(
              `${name} on a ${tone} ${what} on ${on}`,
              under.contrast(
                eightBit(colour(`var(--${name})`, theme, underTint)),
                "WCAG21",
              ),
              4.5,
            ),
          );
        }),
      ),
    );
    expect(found).not.toEqual([]);
    expect(unmet(found)).toEqual([]);
  },
);

const WORKBENCH = "../../../workbench/src/styles.css";
const CLUSTERS = "../../../workbench/src/parts/Clusters.tsx";
const CHIP = "../../../workbench/src/parts/ModeChip.tsx";
const ROW_BUTTON = "../../../workbench/src/parts/rowButton.ts";
const BADGE = "../../../workbench/src/operations/ContextBadge.tsx";
const CONTEXT_COLOURS = [
  "red",
  "orange",
  "yellow",
  "green",
  "blue",
  "purple",
] as const;

const filled = (name: string, theme: Theme, under: Color) =>
  over(colour(`var(--${name})`, theme), under);

/** A part in a cluster's colour: the share of it that the part's own table of classes gives. */
const clusterTint = (
  context: (typeof CONTEXT_COLOURS)[number],
  file: string,
  theme: Theme,
  under: Color,
) => {
  const tint = colour(`var(--context-${context})`, theme);
  const share = new RegExp(
    String.raw`${context}: "(?:before:)?bg-context-${context}/(\d+)"`,
  );
  tint.alpha = Number(classOf(file, share)) / 100;
  return over(tint, under);
};

const texts = (
  what: string,
  theme: Theme,
  under: Color,
  names: readonly string[],
) =>
  names.map((name) =>
    reading(`${name} on ${what}`, textOn(name, theme, under), 4.5),
  );

/** The words of a cluster that is not reached, in the mode's place. */
const troubles = (what: string, theme: Theme, under: Color) =>
  TONES.map((tone) =>
    reading(
      `the words of a cluster in ${tone} on ${what}`,
      under.contrast(
        eightBit(
          colour(
            classOf(
              WORKBENCH,
              new RegExp(
                String.raw`\.twigo-mode-trouble\[data-trouble="${tone}"\] \{\s*color: ([^;]+);`,
              ),
            ),
            theme,
          ),
        ),
        "WCAG21",
      ),
      4.5,
    ),
  );

const chipHover = classOf(CHIP, /hover:before:bg-([\w-]+)/);

test.each(THEMES)(
  "%s: on the active cluster's card, in each colour and in none, its name, its counts, its namespaces, the end of an unlock and the words of its mode or its trouble read at 4.5:1, those that a press opens hovered too",
  (theme) => {
    const bare = surface("sidebar", theme);
    const cards = CONTEXT_COLOURS.map(
      (context) =>
        [
          `the ${context} card`,
          clusterTint(context, CLUSTERS, theme, bare),
          context,
        ] as const,
    );
    const plain = [
      "the card of a cluster with no colour",
      filled("row-active", theme, bare),
      undefined,
    ] as const;
    const found = [...cards, plain].flatMap(([what, card, context]) => {
      const ink = context === undefined ? [] : [`context-${context}-ink`];
      return [
        ...texts(what, theme, card, ["strong", "error", "warn-foreground"]),
        ...(
          [
            [what, card],
            [`hovered ${what}`, filled(chipHover, theme, card)],
          ] as const
        ).flatMap(([on, under]) => [
          ...texts(on, theme, under, ["content", "support", ...ink]),
          ...troubles(on, theme, under),
        ]),
      ];
    });
    expect(unmet(found)).toEqual([]);
  },
);

test.each(THEMES)(
  "%s: the type or the mode of the cluster a dialog acts on reads at 4.5:1 on its colour's tint, over the popover and the card",
  (theme) => {
    const found = CONTEXT_COLOURS.flatMap((context) =>
      (["popover", "card"] as const).flatMap((on) =>
        texts(
          `the ${context} badge on the ${on}`,
          theme,
          clusterTint(context, BADGE, theme, surface(on, theme)),
          [`context-${context}-ink`],
        ),
      ),
    );
    expect(unmet(found)).toEqual([]);
  },
);

test.each(THEMES)(
  "%s: in the window's top row the words of a mode in each cluster colour, those of a cluster that is not reached and what waits read at 4.5:1, hovered and open too",
  (theme) => {
    const row = surface("shell", theme);
    const found = [
      undefined,
      chipHover,
      classOf(ROW_BUTTON, /hover:bg-([\w-]+)/),
      classOf(ROW_BUTTON, /aria-expanded:bg-([\w-]+)/),
    ].flatMap((fill) => {
      const what = `${fill ?? "bare"} in the row`;
      const under = fill === undefined ? row : filled(fill, theme, row);
      return [
        ...texts(what, theme, under, [
          "content",
          "support",
          ...CONTEXT_COLOURS.map((context) => `context-${context}-ink`),
        ]),
        ...troubles(what, theme, under),
      ];
    });
    expect(unmet(found)).toEqual([]);
  },
);

/** Where an extension's light stands: the surface under it and the part drawn over it. */
const LIGHTS = [
  { light: "glow-card", on: "shell", hovered: false, part: "FeatureCard" },
  { light: "glow-tile", on: "editor", hovered: false, part: "StoreTile" },
  { light: "glow-tile-hover", on: "editor", hovered: true, part: "StoreTile" },
  {
    light: "glow-page",
    on: "editor",
    hovered: false,
    part: "ExtensionDetails",
  },
] as const;

/** A logo's colour can be any, and these two move a surface's lightness the furthest. */
const LOGOS = { white: [1, 1, 1], black: [0, 0, 0] } as const;

function lightOver(
  { light, on, hovered }: (typeof LIGHTS)[number],
  logo: keyof typeof LOGOS,
  theme: Theme,
) {
  const strength = Number(tokens[theme].get(light) ?? tokens.light.get(light));
  if (!(strength > 0 && strength <= 1))
    throw new Error(`--${light} is no strength`);
  const resting = surface(on, theme);
  const under = hovered
    ? over(colour("var(--row-hover)", theme), resting)
    : resting;
  return over(new Color("srgb", [...LOGOS[logo]], strength), under);
}

const lit = LIGHTS.flatMap((light) => {
  const drawn = read(`../../../kube/src/extensions/${light.part}.tsx`);
  const roles = new Set([
    "strong",
    "content",
    ...[...drawn.matchAll(/\btext-(strong|content|support|quiet)\b/g)].map(
      ([, name]) => name ?? "",
    ),
  ]);
  return (["white", "black"] as const).map((logo) => ({
    ...light,
    logo,
    roles: [...roles],
    drawn,
  }));
});

test("each light is drawn at its own strength", () => {
  expect(
    lit
      .filter(({ drawn, light }) => !drawn.includes(`opacity-(--${light})`))
      .map(({ light }) => light),
  ).toEqual([]);
});

test.each(THEMES)(
  "%s: the text a part draws over an extension's light reads at 4.5:1 or more for a logo of any colour",
  (theme) => {
    const found = lit.flatMap((light) =>
      light.roles.map((name) =>
        reading(
          `${name} over ${light.light} of a ${light.logo} logo`,
          textOn(name, theme, lightOver(light, light.logo, theme)),
          4.5,
        ),
      ),
    );
    expect(unmet(found)).toEqual([]);
  },
);

test.each(THEMES)(
  "%s: over an extension's light a tile's button keeps its text at 4.5:1 and the page's links their underline at 3:1",
  (theme) => {
    const found = lit.flatMap((light) => {
      const under = lightOver(light, light.logo, theme);
      const of = `over ${light.light} of a ${light.logo} logo`;
      if (light.part === "StoreTile") {
        const fill = light.hovered ? "well-hover" : "well";
        return reading(
          `content on ${fill} ${of}`,
          textOn(
            "content",
            theme,
            over(colour(`var(--${fill})`, theme), under),
          ),
          4.5,
        );
      }
      return light.part === "ExtensionDetails"
        ? reading(
            `${linkRule} underline ${of}`,
            textOn(linkRule, theme, under),
            NON_TEXT,
          )
        : [];
    });
    expect(unmet(found)).toEqual([]);
  },
);
