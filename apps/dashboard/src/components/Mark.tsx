export function Mark({ size = 30 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 100 100" aria-hidden="true">
      <rect width="100" height="100" rx="22" fill="#2A3039" />
      <path d="M30 76V26h18a13 13 0 0 1 0 26H30M46 52l18 24" fill="none" stroke="#F4F5F7" strokeWidth="11" strokeLinecap="round" strokeLinejoin="round" />
      <path d="M78 10Q78 22 90 22Q78 22 78 34Q78 22 66 22Q78 22 78 10Z" fill="#F26B1D" />
    </svg>
  );
}
