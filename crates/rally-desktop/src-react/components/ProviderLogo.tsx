/**
 * Provider logo tile for the model selector: the provider's real mark on
 * a consistent rounded tile, or a monogram fallback for unknown/custom
 * providers. Decorative — the provider name beside it carries the label,
 * so the tile is aria-hidden and never the only identifier.
 */
import { memo, type CSSProperties } from "react";

import { providerLogoMark, providerMonogram } from "../lib/providerLogo";
import { Icon } from "./icons";

export const ProviderLogo = memo(function ProviderLogo({
  providerId,
  displayName,
  size = 18,
}: {
  providerId: string;
  displayName: string;
  /** Tile edge in px; the mark inside scales with it. */
  size?: number;
}) {
  const tile =
    "grid shrink-0 place-items-center rounded-[5px] border border-border/60 bg-raised";
  const style = { width: size, height: size };

  // Virtual groups in the picker: Default and the cross-provider Free list.
  if (providerId === "" || providerId === "__free") {
    return (
      <span aria-hidden="true" className={`${tile} text-muted`} style={style}>
        <Icon
          name={providerId === "__free" ? "bolt" : "spark"}
          className="size-3"
        />
      </span>
    );
  }

  const mark = providerLogoMark(providerId);
  if (mark) {
    const glyph = Math.round(size * 0.72);
    return (
      <span aria-hidden="true" className={tile} style={style}>
        <svg
          viewBox="0 0 24 24"
          width={glyph}
          height={glyph}
          className="provider-logo-mark"
          style={
            {
              "--provider-logo-dark": mark.color,
              "--provider-logo-light": mark.colorLight,
            } as CSSProperties
          }
          fill="currentColor"
          fillRule={mark.fillRule}
          focusable="false"
        >
          {mark.paths.map((path, index) => (
            <path key={index} d={path} />
          ))}
        </svg>
      </span>
    );
  }

  const { initials, hue } = providerMonogram(providerId, displayName);
  return (
    <span
      aria-hidden="true"
      className={`${tile} font-semibold text-white`}
      style={{
        ...style,
        backgroundColor: `hsl(${hue} 45% 32%)`,
        fontSize: Math.max(7, Math.round(size * 0.42)),
        lineHeight: 1,
      }}
    >
      {initials}
    </span>
  );
});
