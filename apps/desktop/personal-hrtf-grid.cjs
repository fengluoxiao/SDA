const crypto = require("node:crypto");

const TRIANGLE_FILE = "triangle-grid.json";
const METHOD = "regular-lat-long-grid-v1";
const MAX_SUPPORT_BYTES = 4 * 1024 * 1024;
const MIRROR_TOLERANCE = 1e-9;

const clamp = (value, low, high) => Math.min(high, Math.max(low, value));
const wrapAzimuth = value => ((value % 360) + 360) % 360;
const angularDifference = (a, b) => Math.abs((((a - b) % 360) + 540) % 360 - 180);
const same = (a, b, tolerance = 1e-7) =>
  Number.isFinite(a) && Number.isFinite(b) && Math.abs(a - b) <= tolerance;

function sha256(bytes) {
  return crypto.createHash("sha256").update(bytes).digest("hex");
}

function direction(position) {
  const azimuth = position.azimuth * Math.PI / 180;
  const elevation = position.elevation * Math.PI / 180;
  return [
    -Math.sin(azimuth) * Math.cos(elevation),
    Math.cos(azimuth) * Math.cos(elevation),
    Math.sin(elevation),
  ];
}

/**
 * Detect the deterministic lat-long grid emitted by the mobile personal-HRTF
 * builder: south pole, elevation rings in SOFA's positive-left azimuth, north
 * pole. The ring's starting azimuth may differ, but every ring must share it.
 */
function regularGrid(positions) {
  if (!Array.isArray(positions) || positions.length < 5) return null;
  if (!positions.every(position =>
    position && Number.isFinite(position.azimuth) && Number.isFinite(position.elevation)
    && Math.abs(position.elevation) <= 90
  )) return null;
  const count = positions.length;
  if (!same(positions[0].elevation, -90) || !same(positions[count - 1].elevation, 90)) return null;
  const firstRingElevation = positions[1].elevation;
  if (firstRingElevation <= -90 || firstRingElevation >= 90) return null;
  let firstRingEnd = 2;
  while (firstRingEnd < count - 1
    && same(positions[firstRingEnd].elevation, firstRingElevation)) firstRingEnd++;
  const azimuthSteps = firstRingEnd - 1;
  if (azimuthSteps < 3 || (count - 2) % azimuthSteps !== 0) return null;
  const rings = (count - 2) / azimuthSteps;
  if (rings < 1) return null;
  const elevationSteps = rings + 1;
  const azimuthOffset = wrapAzimuth(positions[1].azimuth);
  for (let ring = 0; ring < rings; ring++) {
    const expectedElevation = -90 + 180 * (ring + 1) / elevationSteps;
    for (let azimuth = 0; azimuth < azimuthSteps; azimuth++) {
      const position = positions[1 + ring * azimuthSteps + azimuth];
      const expectedAzimuth = azimuthOffset + 360 * azimuth / azimuthSteps;
      if (!same(position.elevation, expectedElevation)
        || angularDifference(position.azimuth, expectedAzimuth) > 1e-7) return null;
    }
  }
  // Match the native loader against the actual manifest directions, not only
  // the idealized ring angles. A single later-ring point can otherwise drift
  // outside the native per-axis 1e-9 mirror tolerance.
  const vectors = positions.map(direction);
  if (!vectors.every(point => vectors.some(mirror =>
    Math.abs(mirror[0] + point[0]) < MIRROR_TOLERANCE
    && Math.abs(mirror[1] - point[1]) < MIRROR_TOLERANCE
    && Math.abs(mirror[2] - point[2]) < MIRROR_TOLERANCE))) return null;
  return { azimuthSteps, elevationSteps, rings };
}

function inverseBasis(directions) {
  const [[a0, b0, c0], [a1, b1, c1], [a2, b2, c2]] = [
    [directions[0][0], directions[1][0], directions[2][0]],
    [directions[0][1], directions[1][1], directions[2][1]],
    [directions[0][2], directions[1][2], directions[2][2]],
  ];
  const determinant =
    a0 * (b1 * c2 - b2 * c1)
    - b0 * (a1 * c2 - a2 * c1)
    + c0 * (a1 * b2 - a2 * b1);
  if (!Number.isFinite(determinant) || Math.abs(determinant) < 1e-12) return null;
  return [
    [(b1 * c2 - b2 * c1) / determinant, (c0 * b2 - b0 * c2) / determinant, (b0 * c1 - b1 * c0) / determinant],
    [(a2 * c1 - a1 * c2) / determinant, (a0 * c2 - a2 * c0) / determinant, (a1 * c0 - a0 * c1) / determinant],
    [(a1 * b2 - a2 * b1) / determinant, (a2 * b0 - a0 * b2) / determinant, (a0 * b1 - a1 * b0) / determinant],
  ];
}

function gridTopology(azimuthSteps, elevationSteps) {
  const rings = elevationSteps - 1;
  const north = azimuthSteps * rings + 1;
  const triangles = [];
  const vertex = (ring, azimuth) => 1 + ring * azimuthSteps + (azimuth % azimuthSteps);
  for (let azimuth = 0; azimuth < azimuthSteps; azimuth++) {
    triangles.push([vertex(0, azimuth + 1), vertex(0, azimuth), 0]);
  }
  for (let ring = 0; ring < rings - 1; ring++) {
    for (let azimuth = 0; azimuth < azimuthSteps; azimuth++) {
      const a = vertex(ring, azimuth);
      const b = vertex(ring, azimuth + 1);
      const belowA = vertex(ring + 1, azimuth);
      const belowB = vertex(ring + 1, azimuth + 1);
      triangles.push([a, b, belowB], [a, belowB, belowA]);
    }
  }
  for (let azimuth = 0; azimuth < azimuthSteps; azimuth++) {
    triangles.push([vertex(rings - 1, azimuth), vertex(rings - 1, azimuth + 1), north]);
  }
  return triangles;
}

/** Generate a closed convex full-sphere mesh for a regular personal grid. */
function generateSupport(positions) {
  const grid = regularGrid(positions);
  if (!grid) return null;
  const directions = positions.map(direction);
  const faces = gridTopology(grid.azimuthSteps, grid.elevationSteps).map(indices => {
    const inverse = inverseBasis(indices.map(index => directions[index]));
    if (!inverse) throw new Error("个人 HRTF 网格包含退化三角面");
    return { indices, inverse };
  });
  const data = {
    positions: positions.map(position => ({
      azimuth: position.azimuth,
      elevation: position.elevation,
    })),
    faces,
  };
  const bytes = Buffer.from(JSON.stringify(data), "utf8");
  if (bytes.length > MAX_SUPPORT_BYTES) throw new Error("个人 HRTF 三角支持文件过大");
  return {
    data,
    bytes,
    sha256: sha256(bytes),
    method: METHOD,
    azimuthSteps: grid.azimuthSteps,
    elevationSteps: grid.elevationSteps,
    vertices: positions.length,
    faces: faces.length,
  };
}

function provenance(support) {
  return {
    version: 1,
    state: support ? "verified" : "unavailable",
    method: support ? support.method : null,
    file: support ? TRIANGLE_FILE : null,
    sha256: support ? support.sha256 : null,
    azimuthSteps: support ? support.azimuthSteps : null,
    elevationSteps: support ? support.elevationSteps : null,
    vertices: support ? support.vertices : null,
    faces: support ? support.faces : null,
    ...(support ? {} : { reason: "positions-do-not-form-a-regular-lat-long-grid" }),
  };
}

function validateSupport(bytes, manifestPositions) {
  if (!Buffer.isBuffer(bytes) || bytes.length < 32 || bytes.length > MAX_SUPPORT_BYTES) {
    throw new Error("三角支持文件尺寸无效");
  }
  const grid = regularGrid(manifestPositions);
  if (!grid) throw new Error("三角支持要求规则经纬个人 HRTF 网格");
  let data;
  try { data = JSON.parse(bytes.toString("utf8")); }
  catch { throw new Error("三角支持文件不是有效 JSON"); }
  if (!data || !Array.isArray(data.positions) || !Array.isArray(data.faces)
    || data.positions.length !== manifestPositions.length) throw new Error("三角支持方向数量不匹配");
  if (data.faces.length !== 2 * grid.azimuthSteps * grid.rings
    || data.faces.length > 8192) throw new Error("三角支持面数量无效");
  const directions = [];
  for (let i = 0; i < data.positions.length; i++) {
    const point = data.positions[i], expected = manifestPositions[i];
    if (!point || !same(point.azimuth, expected.azimuth, 1e-9)
      || !same(point.elevation, expected.elevation, 1e-9)) {
      throw new Error("三角支持方向顺序不匹配");
    }
    directions.push(direction(point));
  }
  const edges = new Map(), used = new Set();
  for (const face of data.faces) {
    if (!face || !Array.isArray(face.indices) || face.indices.length !== 3
      || face.indices.some(index => !Number.isInteger(index) || index < 0 || index >= directions.length)
      || new Set(face.indices).size !== 3
      || !Array.isArray(face.inverse) || face.inverse.length !== 3
      || face.inverse.some(row => !Array.isArray(row) || row.length !== 3
        || row.some(value => !Number.isFinite(value)))) {
      throw new Error("三角支持面定义无效");
    }
    for (let row = 0; row < 3; row++) {
      for (let column = 0; column < 3; column++) {
        const value = face.inverse[row].reduce(
          (sum, coefficient, axis) => sum + coefficient * directions[face.indices[column]][axis],
          0,
        );
        if (!Number.isFinite(value)
          || Math.abs(value - (row === column ? 1 : 0)) > 1e-7) {
          throw new Error("三角支持逆矩阵不匹配");
        }
      }
    }
    const plane = [0, 1, 2].map(column =>
      face.inverse.reduce((sum, row) => sum + row[column], 0));
    if (!plane.every(Number.isFinite) || directions.some(point => {
      const projection = plane.reduce((sum, value, axis) => sum + value * point[axis], 0);
      return !Number.isFinite(projection) || projection > 1 + 1e-7;
    })) {
      throw new Error("三角支持不是凸包");
    }
    face.indices.forEach(index => used.add(index));
    for (let corner = 0; corner < 3; corner++) {
      const a = face.indices[(corner + 1) % 3], b = face.indices[(corner + 2) % 3];
      const key = a < b ? `${a}:${b}` : `${b}:${a}`;
      edges.set(key, (edges.get(key) || 0) + 1);
    }
  }
  if (used.size !== directions.length
    || [...edges.values()].some(count => count !== 2)) {
    throw new Error("三角支持不是闭合球面网格");
  }
  return { ...grid, vertices: directions.length, faces: data.faces.length };
}

module.exports = {
  METHOD,
  TRIANGLE_FILE,
  direction,
  generateSupport,
  provenance,
  regularGrid,
  sha256,
  validateSupport,
};
