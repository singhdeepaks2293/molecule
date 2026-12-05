/**
 * Molecule logo mark: three connected nodes (a minimal network) inside
 * a rounded square. Pure inline SVG — no image assets, no animation.
 * Drawn as a blueprint line drawing: a paper square, a primary rule,
 * and primary nodes.
 */
export function LogoMark({ size = 36 }: { size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 48 48"
      role="img"
      aria-label="Molecule logo"
    >
      <rect
        x="2"
        y="2"
        width="44"
        height="44"
        rx="10"
        fill="var(--surface)"
        stroke="var(--primary)"
        strokeWidth="2"
      />
      <g stroke="var(--primary)" strokeWidth="2.5" fill="none">
        <line x1="16" y1="18" x2="32" y2="18" />
        <line x1="16" y1="18" x2="24" y2="32" />
        <line x1="32" y1="18" x2="24" y2="32" />
      </g>
      <g fill="var(--primary)">
        <circle cx="16" cy="18" r="4" />
        <circle cx="32" cy="18" r="4" />
        <circle cx="24" cy="32" r="4" />
      </g>
    </svg>
  );
}

/**
 * Subtle network-topology illustration for the login page left panel.
 * Static SVG, low contrast, no animation (spec §4.2).
 */
export function TopologyGraphic() {
  return (
    <svg
      className="topology-graphic"
      viewBox="0 0 400 260"
      role="img"
      aria-label="Abstract network topology illustration"
    >
      <g stroke="rgba(255,255,255,0.18)" strokeWidth="1.5" fill="none">
        <line x1="60" y1="60" x2="200" y2="40" />
        <line x1="200" y1="40" x2="330" y2="70" />
        <line x1="60" y1="60" x2="140" y2="150" />
        <line x1="200" y1="40" x2="140" y2="150" />
        <line x1="200" y1="40" x2="270" y2="160" />
        <line x1="330" y1="70" x2="270" y2="160" />
        <line x1="140" y1="150" x2="270" y2="160" />
        <line x1="140" y1="150" x2="90" y2="220" />
        <line x1="270" y1="160" x2="320" y2="225" />
      </g>
      <g fill="rgba(255,255,255,0.85)">
        <circle cx="60" cy="60" r="7" />
        <circle cx="200" cy="40" r="9" />
        <circle cx="330" cy="70" r="7" />
        <circle cx="140" cy="150" r="8" />
        <circle cx="270" cy="160" r="8" />
        <circle cx="90" cy="220" r="6" />
        <circle cx="320" cy="225" r="6" />
      </g>
      <g fill="#93C5FD">
        <circle cx="200" cy="40" r="4" />
        <circle cx="140" cy="150" r="3.5" />
        <circle cx="270" cy="160" r="3.5" />
      </g>
    </svg>
  );
}
