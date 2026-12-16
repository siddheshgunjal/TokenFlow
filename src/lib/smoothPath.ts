/**
 * Smooth SVG path helper shared by the app's line charts.
 *
 * Uses monotone cubic interpolation (Fritsch–Carlson): the cubic Bézier
 * curve passes through every point and never overshoots the data range, so
 * usage peaks cannot bulge past the top of the plot, dips stay above the
 * baseline, and flat stretches stay flat.
 */

export interface SmoothPoint {
  x: number;
  y: number;
}

/**
 * Returns an SVG path (`M` + `C` segments) through all points, or an empty
 * string for an empty input. Points must be ordered by x.
 */
export function smoothPath(points: SmoothPoint[]): string {
  if (points.length === 0) return "";
  const first = points[0];
  let path = `M${first.x.toFixed(2)},${first.y.toFixed(2)}`;
  if (points.length === 1) return path;

  const n = points.length;

  // Secant slopes between consecutive points; a zero-width step (duplicate x
  // after clamping) contributes a flat segment instead of a NaN slope.
  const slopes: number[] = [];
  for (let i = 0; i < n - 1; i += 1) {
    const dx = points[i + 1].x - points[i].x;
    slopes.push(dx === 0 ? 0 : (points[i + 1].y - points[i].y) / dx);
  }

  // Endpoint tangents copy the adjacent slope; interior tangents average the
  // two neighbors and flatten out at local extrema (sign change).
  const tangents: number[] = new Array<number>(n);
  tangents[0] = slopes[0];
  tangents[n - 1] = slopes[n - 2];
  for (let i = 1; i < n - 1; i += 1) {
    tangents[i] =
      slopes[i - 1] * slopes[i] <= 0 ? 0 : (slopes[i - 1] + slopes[i]) / 2;
  }

  // Fritsch–Carlson limiter: keeps each cubic inside the local data range so
  // the smoothed curve cannot overshoot a peak or dip below a trough.
  for (let i = 0; i < n - 1; i += 1) {
    if (slopes[i] === 0) {
      tangents[i] = 0;
      tangents[i + 1] = 0;
      continue;
    }
    const a = tangents[i] / slopes[i];
    const b = tangents[i + 1] / slopes[i];
    const magnitude = Math.hypot(a, b);
    if (magnitude > 3) {
      const scale = 3 / magnitude;
      tangents[i] = scale * a * slopes[i];
      tangents[i + 1] = scale * b * slopes[i];
    }
  }

  for (let i = 0; i < n - 1; i += 1) {
    const dx = (points[i + 1].x - points[i].x) / 3;
    const c1x = points[i].x + dx;
    const c1y = points[i].y + tangents[i] * dx;
    const c2x = points[i + 1].x - dx;
    const c2y = points[i + 1].y - tangents[i + 1] * dx;
    path += ` C${c1x.toFixed(2)},${c1y.toFixed(2)} ${c2x.toFixed(2)},${c2y.toFixed(2)} ${points[i + 1].x.toFixed(2)},${points[i + 1].y.toFixed(2)}`;
  }
  return path;
}
