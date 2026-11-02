export const DEFAULT_TUNING = {
  driftGrip: 4.2,
  driftBoost: 1.06,
  point: 1,
};

export function point() { return { queued: true }; }
export function driftGripHelper() { return DEFAULT_TUNING.driftGrip; }
