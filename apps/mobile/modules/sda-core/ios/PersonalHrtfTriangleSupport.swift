import Foundation
import CryptoKit
import CoreFoundation

// Deterministic full-sphere support for the regular lat-long grids emitted by
// PersonalHrtfProjectBuilder. The native renderer validates the same geometry
// again before using it.
enum PersonalHrtfTriangleSupport {
 static let file = "triangle-grid.json"
 static let method = "regular-lat-long-grid-v1"
 static let maxBytes = 4 * 1024 * 1024
 private static let tolerance = 1e-7

 struct Grid {
  let azimuthSteps: Int
  let elevationSteps: Int
  var rings: Int { elevationSteps - 1 }
 }
 struct Support {
  let data: Data
  let sha256: String
  let azimuthSteps: Int
  let elevationSteps: Int
  let vertices: Int
  let faces: Int
 }
 enum Failure: LocalizedError {
  case message(String)
  var errorDescription: String? { if case .message(let text) = self { return text }; return nil }
 }

 private static func require(_ condition: @autoclosure () -> Bool, _ text: String) throws {
  if !condition() { throw Failure.message(text) }
 }
 private static func number(_ value: Any?) -> Double? {
  guard let value = value as? NSNumber,
   CFGetTypeID(value) != CFBooleanGetTypeID() else { return nil }
  let result = value.doubleValue
  return result.isFinite ? result : nil
 }
 private static func same(_ lhs: Double, _ rhs: Double, _ limit: Double = tolerance) -> Bool {
  abs(lhs - rhs) <= limit
 }
 private static func wrapAzimuth(_ value: Double) -> Double {
  let result = value.truncatingRemainder(dividingBy: 360)
  return (result < 0 ? result + 360 : result)
 }
 private static func angularDifference(_ lhs: Double, _ rhs: Double) -> Double {
  let delta = ((lhs - rhs).truncatingRemainder(dividingBy: 360) + 540)
   .truncatingRemainder(dividingBy: 360) - 180
  return abs(delta)
 }
 private static func direction(_ position: [String: Any]) -> [Double] {
  let azimuth = (number(position["azimuth"]) ?? 0) * .pi / 180
  let elevation = (number(position["elevation"]) ?? 0) * .pi / 180
  return [-sin(azimuth) * cos(elevation), cos(azimuth) * cos(elevation), sin(elevation)]
 }
 private static func positions(_ rows: [[String: Any]]) -> [(azimuth: Double, elevation: Double)]? {
  var result: [(Double, Double)] = []
  result.reserveCapacity(rows.count)
  for row in rows {
   guard let azimuth = number(row["azimuth"]), let elevation = number(row["elevation"]),
    abs(elevation) <= 90 else { return nil }
   result.append((azimuth, elevation))
  }
  return result
 }
 static func regularGrid(_ rows: [[String: Any]]) -> Grid? {
  guard rows.count >= 5, let points = positions(rows) else { return nil }
  let count = points.count
  guard same(points[0].elevation, -90), same(points[count - 1].elevation, 90) else { return nil }
  let firstRingElevation = points[1].elevation
  guard firstRingElevation > -90, firstRingElevation < 90 else { return nil }
  var firstRingEnd = 2
  while firstRingEnd < count - 1, same(points[firstRingEnd].elevation, firstRingElevation) {
   firstRingEnd += 1
  }
  let azimuthSteps = firstRingEnd - 1
  guard azimuthSteps >= 3, (count - 2) % azimuthSteps == 0 else { return nil }
  let rings = (count - 2) / azimuthSteps
  guard rings >= 1 else { return nil }
  let elevationSteps = rings + 1
  let azimuthOffset = wrapAzimuth(points[1].azimuth)
  for ring in 0..<rings {
   let expectedElevation = -90 + 180 * Double(ring + 1) / Double(elevationSteps)
   for azimuth in 0..<azimuthSteps {
    let point = points[1 + ring * azimuthSteps + azimuth]
    let expectedAzimuth = azimuthOffset + 360 * Double(azimuth) / Double(azimuthSteps)
    guard same(point.elevation, expectedElevation),
     angularDifference(point.azimuth, expectedAzimuth) <= tolerance else { return nil }
   }
  }
  // Match the native loader against the actual manifest directions, not only
  // the idealized ring angles. A single later-ring point can otherwise drift
  // outside the native per-axis 1e-9 mirror tolerance.
  let vectors = rows.map(direction)
  guard vectors.allSatisfy({ point in
   vectors.contains { mirror in
    abs(mirror[0] + point[0]) < 1e-9
     && abs(mirror[1] - point[1]) < 1e-9
     && abs(mirror[2] - point[2]) < 1e-9
   }
  }) else { return nil }
  return Grid(azimuthSteps: azimuthSteps, elevationSteps: elevationSteps)
 }
 private static func inverseBasis(_ directions: [[Double]]) -> [[Double]]? {
  let a0 = directions[0][0], b0 = directions[1][0], c0 = directions[2][0]
  let a1 = directions[0][1], b1 = directions[1][1], c1 = directions[2][1]
  let a2 = directions[0][2], b2 = directions[1][2], c2 = directions[2][2]
  let determinant = a0 * (b1 * c2 - b2 * c1)
   - b0 * (a1 * c2 - a2 * c1)
   + c0 * (a1 * b2 - a2 * b1)
  guard determinant.isFinite, abs(determinant) >= 1e-12 else { return nil }
  return [
   [(b1 * c2 - b2 * c1) / determinant, (c0 * b2 - b0 * c2) / determinant, (b0 * c1 - b1 * c0) / determinant],
   [(a2 * c1 - a1 * c2) / determinant, (a0 * c2 - a2 * c0) / determinant, (a1 * c0 - a0 * c1) / determinant],
   [(a1 * b2 - a2 * b1) / determinant, (a2 * b0 - a0 * b2) / determinant, (a0 * b1 - a1 * b0) / determinant],
  ]
 }
 private static func topology(azimuthSteps: Int, elevationSteps: Int) -> [[Int]] {
  let rings = elevationSteps - 1
  let north = azimuthSteps * rings + 1
  func vertex(_ ring: Int, _ azimuth: Int) -> Int {
   1 + ring * azimuthSteps + (azimuth % azimuthSteps)
  }
  var faces: [[Int]] = []
  faces.reserveCapacity(2 * azimuthSteps * rings)
  for azimuth in 0..<azimuthSteps {
   faces.append([vertex(0, azimuth + 1), vertex(0, azimuth), 0])
  }
  for ring in 0..<(rings - 1) {
   for azimuth in 0..<azimuthSteps {
    let a = vertex(ring, azimuth), b = vertex(ring, azimuth + 1)
    let belowA = vertex(ring + 1, azimuth), belowB = vertex(ring + 1, azimuth + 1)
    faces.append([a, b, belowB])
    faces.append([a, belowB, belowA])
   }
  }
  for azimuth in 0..<azimuthSteps {
   faces.append([vertex(rings - 1, azimuth), vertex(rings - 1, azimuth + 1), north])
  }
  return faces
 }
 private static func hex(_ data: Data) -> String {
  SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
 }

 static func generate(_ rows: [[String: Any]]) throws -> Support? {
  guard let grid = regularGrid(rows), let points = positions(rows) else { return nil }
  let vectors = rows.map(direction)
  let faceRows: [[String: Any]] = try topology(
   azimuthSteps: grid.azimuthSteps, elevationSteps: grid.elevationSteps
  ).map { indices in
   guard let inverse = inverseBasis(indices.map { vectors[$0] }) else {
    throw Failure.message("个人 HRTF 网格包含退化三角面")
   }
   return ["indices": indices, "inverse": inverse]
  }
  let encodedPositions: [[String: Any]] = points.map {
   ["azimuth": $0.azimuth, "elevation": $0.elevation]
  }
  let data = try JSONSerialization.data(
   withJSONObject: ["positions": encodedPositions, "faces": faceRows], options: [.sortedKeys]
  )
  try require(data.count <= maxBytes, "个人 HRTF 三角支持文件过大")
  return Support(
   data: data, sha256: hex(data), azimuthSteps: grid.azimuthSteps,
   elevationSteps: grid.elevationSteps, vertices: rows.count, faces: faceRows.count
  )
 }

 static func provenance(_ support: Support?) -> [String: Any] {
  guard let support else {
   return [
    "version": 1, "state": "unavailable", "method": NSNull(), "file": NSNull(),
    "sha256": NSNull(), "azimuthSteps": NSNull(), "elevationSteps": NSNull(),
    "vertices": NSNull(), "faces": NSNull(),
    "reason": "positions-do-not-form-a-regular-lat-long-grid",
   ]
  }
  return [
   "version": 1, "state": "verified", "method": method, "file": file,
   "sha256": support.sha256, "azimuthSteps": support.azimuthSteps,
   "elevationSteps": support.elevationSteps, "vertices": support.vertices,
   "faces": support.faces,
  ]
 }

 static func validate(_ data: Data, rows: [[String: Any]]) throws -> Grid {
  try require(data.count >= 32 && data.count <= maxBytes, "三角支持文件尺寸无效")
  guard let grid = regularGrid(rows) else {
   throw Failure.message("三角支持要求规则经纬个人 HRTF 网格")
  }
  guard let decoded = try? JSONSerialization.jsonObject(with: data),
   let object = decoded as? [String: Any],
   let encodedPositions = object["positions"] as? [[String: Any]],
   let encodedFaces = object["faces"] as? [[String: Any]],
   encodedPositions.count == rows.count else {
   throw Failure.message("三角支持文件无效")
  }
  try require(
   encodedFaces.count == 2 * grid.azimuthSteps * grid.rings && encodedFaces.count <= 8192,
   "三角支持面数量无效"
  )
  var vectors: [[Double]] = []
  vectors.reserveCapacity(rows.count)
  for index in rows.indices {
   guard let azimuth = number(encodedPositions[index]["azimuth"]),
    let elevation = number(encodedPositions[index]["elevation"]),
    let expectedAzimuth = number(rows[index]["azimuth"]),
    let expectedElevation = number(rows[index]["elevation"]),
    same(azimuth, expectedAzimuth, 1e-9), same(elevation, expectedElevation, 1e-9) else {
    throw Failure.message("三角支持方向顺序不匹配")
   }
   vectors.append(direction(encodedPositions[index]))
  }
  var used = Set<Int>(), edges: [String: Int] = [:]
  for face in encodedFaces {
   guard let rawIndices = face["indices"] as? [Any], rawIndices.count == 3,
    let rawInverse = face["inverse"] as? [[Any]], rawInverse.count == 3 else {
    throw Failure.message("三角支持面定义无效")
   }
   var indices: [Int] = []
   for raw in rawIndices {
    guard let value = number(raw), value.rounded() == value,
     value >= 0, value < Double(vectors.count) else {
     throw Failure.message("三角支持面定义无效")
    }
    indices.append(Int(value))
   }
   guard Set(indices).count == 3 else { throw Failure.message("三角支持面定义无效") }
   var inverse: [[Double]] = []
   for row in rawInverse {
    guard row.count == 3 else { throw Failure.message("三角支持面定义无效") }
    var values: [Double] = []
    for raw in row {
     guard let value = number(raw) else { throw Failure.message("三角支持面定义无效") }
     values.append(value)
    }
    inverse.append(values)
   }
   for row in 0..<3 {
    for column in 0..<3 {
     var value = 0.0
     for axis in 0..<3 { value += inverse[row][axis] * vectors[indices[column]][axis] }
     try require(
      value.isFinite && abs(value - (row == column ? 1 : 0)) <= tolerance,
      "三角支持逆矩阵不匹配"
     )
    }
   }
   let plane = (0..<3).map { column in inverse.reduce(0) { $0 + $1[column] } }
   try require(plane.allSatisfy { $0.isFinite }, "三角支持不是凸包")
   for vector in vectors {
    let projection = zip(plane, vector).reduce(0) { sum, pair in
     sum + pair.0 * pair.1
    }
    try require(projection.isFinite && projection <= 1 + tolerance, "三角支持不是凸包")
   }
   for index in indices { used.insert(index) }
   for corner in 0..<3 {
    let lhs = indices[(corner + 1) % 3], rhs = indices[(corner + 2) % 3]
    let key = lhs < rhs ? "\(lhs):\(rhs)" : "\(rhs):\(lhs)"
    edges[key, default: 0] += 1
   }
  }
  try require(
   used.count == vectors.count && edges.values.allSatisfy { $0 == 2 },
   "三角支持不是闭合球面网格"
  )
  return grid
 }
}
