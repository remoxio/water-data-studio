// Water Data Studio sample database for MongoDB 8.0: river gauging stations
// with generated hourly measurements. Re-creates the `waterdata` database
// (and its users and roles) each run; the `wds` database is left alone.
//
// Object types: collections with $jsonSchema validators and a collation, a
// time-series collection, a capped collection, a clustered collection, views,
// an on-demand materialized view ($merge), indexes (unique, compound,
// partial, TTL, text, 2dsphere, hashed, wildcard, sparse), a GridFS bucket,
// stored JavaScript (system.js), user-defined roles and a database user.

const PASSWORD = "Wds_Test_2026";
const HOURS = 90 * 24;
const HOUR_MS = 3600 * 1000;
const DAY_MS = 24 * HOUR_MS;

const wd = db.getSiblingDB("waterdata");
wd.dropAllUsers();
wd.dropAllRoles();
wd.dropDatabase();

const now = new Date(Math.floor(Date.now() / HOUR_MS) * HOUR_MS);
const start = new Date(now.getTime() - HOURS * HOUR_MS);
const int = (n) => NumberInt(n);
const round = (x, digits) => Math.round(x * 10 ** digits) / 10 ** digits;

// Collections -----------------------------------------------------------------

wd.createCollection("rivers", {
  collation: { locale: "hu" },
  validator: {
    $jsonSchema: {
      bsonType: "object",
      required: ["_id", "name", "length_km", "countries"],
      additionalProperties: false,
      properties: {
        _id: { bsonType: "int" },
        name: { bsonType: "string" },
        length_km: { bsonType: "double", minimum: 0, exclusiveMinimum: true },
        countries: { bsonType: "array", minItems: 1, items: { bsonType: "string", pattern: "^[A-Z]{2}$" } },
      },
    },
  },
});

wd.createCollection("stations", {
  validator: {
    $and: [
      {
        $jsonSchema: {
          bsonType: "object",
          required: ["_id", "code", "name", "river_id", "location", "status", "warning_level_cm", "alarm_level_cm", "installed_on"],
          properties: {
            _id: { bsonType: "int" },
            code: { bsonType: "string", pattern: "^[A-Z]{2}[0-9]{3}$", description: "Two letters for the river, three digits" },
            name: { bsonType: "string" },
            river_id: { bsonType: "int" },
            location: {
              bsonType: "object",
              required: ["type", "coordinates"],
              properties: {
                type: { enum: ["Point"] },
                coordinates: { bsonType: "array", minItems: 2, maxItems: 2, items: { bsonType: "double" } },
              },
            },
            status: { enum: ["active", "maintenance", "retired"] },
            warning_level_cm: { bsonType: "int", minimum: -500, maximum: 2000 },
            alarm_level_cm: { bsonType: "int", minimum: -500, maximum: 2000 },
            installed_on: { bsonType: "date" },
            retired_on: { bsonType: "date" },
            tags: { bsonType: "array", items: { bsonType: "string" } },
          },
        },
      },
      { $expr: { $gt: ["$alarm_level_cm", "$warning_level_cm"] } },
    ],
  },
  validationLevel: "strict",
  validationAction: "error",
});

wd.createCollection("measurements", {
  timeseries: { timeField: "measured_at", metaField: "station_id", granularity: "hours" },
});

wd.createCollection("alerts", {
  validator: {
    $jsonSchema: {
      bsonType: "object",
      required: ["_id", "station_id", "code", "raised_at", "level", "water_level_cm", "acknowledged"],
      properties: {
        _id: { bsonType: "int", minimum: 1000 },
        station_id: { bsonType: "int" },
        code: { bsonType: "string" },
        raised_at: { bsonType: "date" },
        level: { enum: ["yellow", "orange", "red"] },
        water_level_cm: { bsonType: "double" },
        acknowledged: { bsonType: "bool" },
      },
    },
  },
});

wd.createCollection("maintenance_windows", {
  validator: {
    $and: [
      {
        $jsonSchema: {
          bsonType: "object",
          required: ["_id", "station_id", "starts_at", "ends_at"],
          properties: {
            _id: { bsonType: "int" },
            station_id: { bsonType: "int" },
            starts_at: { bsonType: "date" },
            ends_at: { bsonType: "date" },
            note: { bsonType: "string" },
          },
        },
      },
      { $expr: { $lt: ["$starts_at", "$ends_at"] } },
    ],
  },
});

wd.createCollection("station_audit", {
  clusteredIndex: { key: { _id: 1 }, unique: true, name: "station_audit_clustered" },
});

wd.createCollection("ingest_log", { capped: true, size: 1024 * 1024, max: 1000 });
wd.createCollection("notifications");
wd.createCollection("counters");
wd.createCollection("daily_summary");

// Indexes ---------------------------------------------------------------------

wd.rivers.createIndex({ name: 1 }, { unique: true, name: "rivers_name" });
wd.stations.createIndex({ code: 1 }, { unique: true, name: "stations_code" });
wd.stations.createIndex({ location: "2dsphere" }, { name: "stations_location" });
wd.stations.createIndex({ name: "text", tags: "text" }, { name: "stations_text", default_language: "hungarian" });
wd.stations.createIndex({ retired_on: 1 }, { sparse: true, name: "stations_retired" });
wd.measurements.createIndex({ station_id: 1, measured_at: -1 }, { name: "measurements_station_time" });
wd.alerts.createIndex({ station_id: 1, raised_at: -1 }, { name: "alerts_open", partialFilterExpression: { acknowledged: false } });
wd.alerts.createIndex({ code: "hashed" }, { name: "alerts_code" });
wd.notifications.createIndex({ expires_at: 1 }, { expireAfterSeconds: 0, name: "notifications_ttl" });
wd.station_audit.createIndex({ "new_row.$**": 1 }, { name: "station_audit_new_row" });
wd.daily_summary.createIndex({ station_id: 1, day: 1 }, { unique: true, name: "daily_summary_key" });

// Stored JavaScript -----------------------------------------------------------

wd.system.js.insertOne({
  _id: "level_status",
  value: new Code(
    "function (level, warning, alarm) {\n" +
      "  if (level >= alarm + 50) return 'red';\n" +
      "  if (level >= alarm) return 'orange';\n" +
      "  if (level >= warning) return 'yellow';\n" +
      "  return 'green';\n" +
      "}"
  ),
});

// Data ------------------------------------------------------------------------

const rivers = [
  [1, "Duna", 2850, ["DE", "AT", "SK", "HU", "HR", "RS", "RO", "BG", "MD", "UA"]],
  [2, "Tisza", 966, ["UA", "RO", "HU", "SK", "RS"]],
  [3, "Dráva", 749, ["IT", "AT", "SI", "HR", "HU"]],
  [4, "Rába", 311, ["AT", "HU"]],
  [5, "Maros", 761, ["RO", "HU"]],
  [6, "Szamos", 418, ["RO", "HU"]],
  [7, "Körös", 91, ["HU"]],
  [8, "Zagyva", 179, ["HU"]],
];
wd.rivers.insertMany(rivers.map(([id, name, length, countries]) => ({ _id: int(id), name, length_km: Double(length), countries })));

const stations = [
  [1, "DU001", "Budapest", 1, 47.4979, 19.0402, "active", 650, 750, "1960-04-01"],
  [2, "DU002", "Mohács", 1, 45.9928, 18.683, "active", 700, 800, "1965-06-01"],
  [3, "DU003", "Esztergom", 1, 47.7928, 18.74, "active", 600, 700, "1972-03-15"],
  [4, "DU004", "Paks", 1, 46.623, 18.857, "active", 650, 750, "1981-09-01"],
  [5, "TI001", "Szeged", 2, 46.253, 20.1414, "active", 700, 800, "1958-05-20"],
  [6, "TI002", "Szolnok", 2, 47.1621, 20.1825, "active", 650, 750, "1961-07-01"],
  [7, "TI003", "Tokaj", 2, 48.1196, 21.4106, "active", 600, 700, "1970-10-10"],
  [8, "TI004", "Vásárosnamény", 2, 48.1259, 22.3128, "retired", 550, 650, "1955-01-01"],
  [9, "DR001", "Barcs", 3, 45.96, 17.458, "active", 350, 450, "1975-04-01"],
  [10, "DR002", "Drávaszabolcs", 3, 45.804, 18.208, "active", 400, 500, "1978-08-01"],
  [11, "RA001", "Győr", 4, 47.6875, 17.6504, "active", 300, 400, "1968-02-01"],
  [12, "RA002", "Szentgotthárd", 4, 46.9525, 16.2735, "active", 250, 350, "1990-05-05"],
  [13, "MA001", "Makó", 5, 46.219, 20.48, "active", 400, 500, "1966-03-01"],
  [14, "SZ001", "Csenger", 6, 47.835, 22.68, "active", 450, 550, "1973-11-11"],
  [15, "KO001", "Gyula", 7, 46.646, 21.281, "active", 500, 600, "1969-07-07"],
  [16, "ZA001", "Jásztelek", 8, 47.484, 20.001, "active", 350, 450, "1985-09-09"],
];
const border = new Set(["DU002", "TI004", "DR001", "DR002", "RA002", "MA001", "SZ001", "KO001"]);
wd.stations.insertMany(
  stations.map(([id, code, name, riverId, lat, lon, status, warn, alarm, installed]) => {
    const doc = {
      _id: int(id),
      code,
      name,
      river_id: int(riverId),
      location: { type: "Point", coordinates: [Double(lon), Double(lat)] },
      status,
      warning_level_cm: int(warn),
      alarm_level_cm: int(alarm),
      installed_on: new Date(installed + "T00:00:00Z"),
      tags: [rivers[riverId - 1][1].toLowerCase(), "automatic"].concat(border.has(code) ? ["border"] : []),
    };
    if (status === "retired") doc.retired_on = new Date("2015-12-31T00:00:00Z");
    return doc;
  })
);

// Hourly readings for 90 days: a slow swing, a deterministic ripple and a
// flood wave 20 days ago (6 hours later at each next station) that crosses
// the warning and alarm levels. Paks stops reporting 10 days ago.
let batch = [];
const ingest = [];
for (const [id, code, , riverId, , , status, warn, alarm] of stations) {
  if (status === "retired") continue;
  const lengthKm = rivers[riverId - 1][2];
  let perDay = 0;
  for (let h = 0; h <= HOURS; h++) {
    if (code === "DU004" && h > HOURS - 240) break;
    const days = h / 24;
    const level = round(
      warn * 0.55 +
        warn * 0.2 * Math.sin((days / 45) * 2 * Math.PI + id) +
        alarm * 0.6 * Math.exp(-Math.min(((h - (HOURS - 480 + id * 6)) / 24 / 1.5) ** 2, 50)) +
        7.5 * Math.sin(h * 12.9898 + id * 78.233),
      1
    );
    batch.push({
      measured_at: new Date(start.getTime() + h * HOUR_MS),
      station_id: int(id),
      level_cm: Double(level),
      flow_m3s: Double(round((Math.max(level, 0) / 100) ** 1.6 * lengthKm / 10, 2)),
      water_temp_c: Double(round(11 + 7 * Math.sin(((days + 200) / 365) * 2 * Math.PI) + Math.sin(h * 7.31 + id), 1)),
    });
    perDay++;
    if (h % 24 === 23 || h === HOURS) {
      ingest.push({ at: new Date(start.getTime() + h * HOUR_MS), station_id: int(id), readings: int(perDay), status: "ok" });
      perDay = 0;
    }
    if (batch.length === 5000) {
      wd.measurements.insertMany(batch);
      batch = [];
    }
  }
}
if (batch.length) wd.measurements.insertMany(batch);
ingest.sort((a, b) => a.at - b.at || a.station_id - b.station_id);
wd.ingest_log.insertMany(ingest);

// Alerts: every reading at or above the warning level, numbered from 1000.
wd.measurements.aggregate([
  { $lookup: { from: "stations", localField: "station_id", foreignField: "_id", as: "s" } },
  { $unwind: "$s" },
  {
    $set: {
      level: {
        $switch: {
          branches: [
            { case: { $gte: ["$level_cm", { $add: ["$s.alarm_level_cm", 50] }] }, then: "red" },
            { case: { $gte: ["$level_cm", "$s.alarm_level_cm"] }, then: "orange" },
            { case: { $gte: ["$level_cm", "$s.warning_level_cm"] }, then: "yellow" },
          ],
          default: null,
        },
      },
    },
  },
  { $match: { level: { $ne: null } } },
  { $set: { order: { $add: [{ $toLong: "$measured_at" }, "$station_id"] } } },
  { $setWindowFields: { sortBy: { order: 1 }, output: { n: { $documentNumber: {} } } } },
  {
    $project: {
      _id: { $toInt: { $add: [999, "$n"] } },
      station_id: 1,
      code: "$s.code",
      raised_at: "$measured_at",
      level: 1,
      water_level_cm: "$level_cm",
      acknowledged: { $literal: false },
    },
  },
  { $merge: { into: "alerts", whenMatched: "fail", whenNotMatched: "insert" } },
]);
const lastAlert = wd.alerts.find().sort({ _id: -1 }).limit(1).toArray();
wd.counters.insertOne({ _id: "alert_no", seq: lastAlert.length ? lastAlert[0]._id : int(999) });

wd.notifications.insertMany(
  wd.alerts
    .find({ level: "red" })
    .sort({ _id: 1 })
    .toArray()
    .map((a) => ({
      alert_no: a._id,
      code: a.code,
      channel: "sms",
      message: `${a.code}: ${a.water_level_cm} cm`,
      sent_at: a.raised_at,
      expires_at: new Date(a.raised_at.getTime() + 365 * DAY_MS),
    }))
);

// Photos of the staff gauges, PNG as binary data.
wd.station_photos.insertMany([
  { _id: int(1), station_id: int(1), taken_on: new Date("2025-09-18"), photo: Binary.createFromBase64("iVBORw0KGgoAAAANSUhEUgAAAHgAAABQBAMAAAAgtay6AAAAHlBMVEX19fX61lyw1vCWxOhglkhhktE0ZaTIKCg8PDweMloeSmMBAAABQUlEQVR42u2YwW2DMBSGP0eWuMICFfIK3aDqCl0hK3CtemOLjpARMgliA3JsWglyQQ4mdsCvVaQi+2Aeln/7+X9+7xeoZ+RtRwJHNW2thl0p3bmBvhWCe9sJwO2kfyjbvfPY+iXpABjG106ys3IeD73b+Qkgvzd1D3x/+sBq2euvd/jwu12AysUpWSxNzSrqEHixnetUAKPAWVWxCba1FGg84HJF9bXKouejhpB0ZBW1K0nadWRcxLvCuWYmZ3ruSmAFEybMBI9nFtiOVtYr2PzLu61e1yHfrPVziAYDLy08Hf8uMeLYduOeqqesDHVYkQyaJfO5+kYiI8wUKkmohpMl8Y5Z3oxqAHVlP8pMoRKEak1KeU0tTimKlFXxoVqXUiPLQzcd1VF5NLFVsYG/Fau0uZeCG/8nsCilQKn9L858AU/wVdglAHKpAAAAAElFTkSuQmCC", 0), caption: "Staff gauge at Budapest" },
  { _id: int(2), station_id: int(2), taken_on: new Date("2025-10-02"), photo: Binary.createFromBase64("iVBORw0KGgoAAAANSUhEUgAAAHgAAABQBAMAAAAgtay6AAAAHlBMVEX19fX61lyw1vCWxOhglkhhktE0ZaTIKCg8PDweMloeSmMBAAABM0lEQVR42u1Yyw3CMAx9qSJxJQugKiuwAWIFVmCFXuHYG6MwApNU2aAcqZAKB0ST0BRiIxUQySGxrL7Ysf3yqZiD3zIkMKlJ2uetgeZabg1QccGm6+jg1unHjbbxht8tkpqOudQcy1NvGK+21wCaHSA44NMG2LpeM9xWLLcnBUqhmGtuyrQBksCTouBX2DdFW3KBOgDOTYS3echylt9mbM1QbVvgA9geQllwhqaEj+3AvrY/gx4OmB5cnn4R7b7R6FTpT9W2WMYhV5103pPBABYGmB2+hBi0aPt5T7snbxuqAYjpc/HOH6uVvXOTIKZUcVJ1OXZBfCLmPa0EAOeaQhJTqhipiqFUUJRsSkElVtFTFUcpZZ9UVitJPHJkof7hb0Wm3Sc/EVyFn8AsSgFCrN9Y8xUZI1QTQocH7gAAAABJRU5ErkJggg==", 0), caption: "Staff gauge at Mohács" },
  { _id: int(3), station_id: int(3), taken_on: new Date("2026-03-11"), photo: Binary.createFromBase64("iVBORw0KGgoAAAANSUhEUgAAAHgAAABQBAMAAAAgtay6AAAAHlBMVEX19fX61lyw1vCWxOhglkhhktE0ZaTIKCg8PDweMloeSmMBAAABPUlEQVR42u1YSw6CMBB9Q5qwhQuYplfwBsYreAWvwNa44xYewSN4EsINcOknARciUmixHRMX2C7a6edNp286nQAtwS8RAtiriMnZApHk7lwAdckE113FAJe9+qds11ozp0tSWaeatq04O5PW/PRuJ2cASF7dLYDbwRVMutWXHbB3NzsFKGGHZNrvxBlyH7BWrnl4AL3AcZZhFmwLLlAZwLJ0sFaado7kU6M5TcQZcj39CN2QVolRwzXHIHWJoSkWDcpOmLIeT31gezKLTrtK/d/dprXbuk0n3Y/eYACrElicvmBb93t4PXnPUIUuIVpFieFaMUqHHmJwFcdVzbkjcUKUo1EBAPRm30sMrmK4yiWkjKJghxTSEFX+rnILqZblpuqPCq846smUzvRvxSg311xwYf4EZoUUQLT94swPPrBV2EIqgp8AAAAASUVORK5CYII=", 0), caption: "Staff gauge at Esztergom" },
  { _id: int(4), station_id: int(4), taken_on: new Date("2026-04-27"), photo: Binary.createFromBase64("iVBORw0KGgoAAAANSUhEUgAAAHgAAABQBAMAAAAgtay6AAAAHlBMVEX19fX61lyw1vCWxOhglkhhktE0ZaTIKCg8PDweMloeSmMBAAABQElEQVR42u1YwY2DMBCcjVbiCw1EyC1cB6e0cC2kBb7R/ejiSkgJqQTRAXlechLkgxzsYIfdO0U6ZD/swfLYy6x3V0Bv0LcNElnU2H1ssCm1JzdA3yrJve0U5HbSv1Tt3hlWfEm6Ox7GsdOcTM7w0rudnwEgDyzdA7h+BckUtfr7AHxGzC4AytUhWUSWZhXqKDnWLnVKgCJyVlVYhdqsJZoZcrkg8dqiwv6sQahqZBVqtxqxa8i4yewOlxpeJWPflMAOJiyYCb6eeaK2pKh6ZPMv7zbtljE/LPo5iskA3ltge/q7wJCp7fo9ZU9dGupg62MQlvDX8kN1FMDkKo2rhrMVMQLLh1kGALqrL4LJVQpXLQmpWcjqkEKRokruqmUhNao8dNNZFsXRBFOxlr8Vz2pzryU385/AqpACiPa/eOcbEKNV2OwzlOYAAAAASUVORK5CYII=", 0), caption: "Staff gauge at Paks" },
  { _id: int(5), station_id: int(5), taken_on: new Date("2025-11-05"), photo: Binary.createFromBase64("iVBORw0KGgoAAAANSUhEUgAAAHgAAABQBAMAAAAgtay6AAAAHlBMVEX19fX61lyw1vCWxOhZpa9glkjIKCg8PDwseIIeMloHPuTEAAABKklEQVR42u1XzQ3CIBT+sMQzrqALNMEBPLiCK3QAp/DouVM4QA8dwQkMCxi9Wmv1oKltQQvPpP5BUnghfLzmfe97AJOgtx482Klx65WFwpDquVDAhgpWZecOLip9t9FWteHLk2TntPy8o3gWtaHL3GZABOC4IglD7A9LYE77bSZeoYr1o4isZ2SxL4BO4J+JNqcCpQEcrttxQWjyHITXHU9rc7QR34EN8P2OEBh3yGLUsSW4PqvvIB8H7OHFJJAt0dadWlMl35XbbGaHnJZWnjpnWAKMBLBVHyIM+2jvNd599aSVoQQAnzw3x2iuZQt7qsT181S9RlWelnJ/Yo61WU9V11TZSMpoeqq6pcpOUrcjNk+qs/9IFXd7hDIqeKA/taZUSQHcgSq9XQAyf16bDfN9nAAAAABJRU5ErkJggg==", 0), caption: "Staff gauge at Szeged" },
  { _id: int(6), station_id: int(6), taken_on: new Date("2026-02-20"), photo: Binary.createFromBase64("iVBORw0KGgoAAAANSUhEUgAAAHgAAABQBAMAAAAgtay6AAAAHlBMVEX19fX61lyw1vCWxOhZpa9glkjIKCg8PDwseIIeMloHPuTEAAABNklEQVR42u1XwQ2CMBR9FeK5rqALkNQBPLiCKzCAU3j0zBQOwIERmMB0AYNXFdGDpgJtoa2GRO1PaH9+eP3kv/9KSxjcbQQPtrKw5lccU9fMFQf2rmAuBntwVRuHrTZvTD/dJEUrcCtcMtPGNGRvk9qotBWAy04jDHrs/urTFljrPptQYOIsSdINHcdI9OAeOyd+A7QCj+MYP1Ht0BXIFOAo78cFkSpzED1WvOba3hbAFvh1RgiUK5wTNLEC3IzKKzB9wbQHk4D1VFtOakwV+8reJisz5FJ4ZWadOQVmFDjwzwnDvNpHiXe/e7ptQymAcNHtztF+l2zMqaKPx1P1HlVlJhTb4c6lqKdqaKpMJKV0PVXDUmUmqedfskzr0X+kyuJMcivaFz4LsHzrIktXSQGhBVWy3QEzn2CJEGgoGAAAAABJRU5ErkJggg==", 0), caption: "Staff gauge at Szolnok" },
  { _id: int(7), station_id: int(7), taken_on: new Date("2026-05-08"), photo: Binary.createFromBase64("iVBORw0KGgoAAAANSUhEUgAAAHgAAABQBAMAAAAgtay6AAAAHlBMVEX19fX61lyw1vCWxOhZpa9glkjIKCg8PDwseIIeMloHPuTEAAABN0lEQVR42u1Xwa3CMAx9oRXndAMkFqgUBuDACqzQAZiCI+dOwQA9MAIToC6AyhV+f+FACbQJbWykHiCWGltpXhz5xa4rFPgyggeTJOxfcsBowvV8AKqcCa70wADnL+Og0a4a6ksuSdH9/lrrguNZNNSgd1ueAEACWAL425LAQg/nDbAiHjsChGSnZFTrcYKUDH7IJfUFkAQeJwm+ItohF6gs4Hjfjwtim+cgvu/4v7dHG+kT2AI/e4TAusMlRROrwc1Zcwf1PmBvG5NA9UTbdOpMlfq9uy2WbusW2ip35GNnwFQCx5wZ7ZPBu6+evDKUAQjn3eYM7bVi7U6VvD+eqs+oKnc66TrMmTHrqRqaKpeUspqeqmGpckup+kNXZq+zv0gVoSe5Fu1/SgI4MnuSBTelgJBAlSk3oMRfpjy0rwsAAAAASUVORK5CYII=", 0), caption: "Staff gauge at Tokaj" },
  { _id: int(9), station_id: int(9), taken_on: new Date("2025-08-30"), photo: Binary.createFromBase64("iVBORw0KGgoAAAANSUhEUgAAAHgAAABQBAMAAAAgtay6AAAAHlBMVEX19fX61lyw1vCWxOhVucNglkgojJbIKCg8PDweMlptkZMkAAABQElEQVR42u1YUYqDMBB9iYH+6g3EEwi5k1fwd+mft+iFCj1B8Abdz3Vhs/uhtdEkNRmKLJIBzTDMy4SZeUmUSdCFI4GjRDhsCrykRlaA7olgPb8I4N5475ptvRiO2ST3leF3Gu+UyGwx7Nrb+ScA5LZrA+D78hrMfKv++gDOW8suAJaTKVm4XU8tum2wR4YubYBR4FPb4hDZFlSgdIDr2zYuq12Rs3qc8efm7e0ZuAI/7wiZc4ahwxI7g5dWewbpT5j3YpLJjWzbQYNLJVNv70iMIsqdFf8j26wJp+8oBmFCI1+Bsh+f925DCnhcOL1qibXvBK6e00Wo6aCjlEr3cxJfqKVlFQDAjezHqKlUhFKFUMqpCjKlUCVWxZcqjFJTlrUyrSKKR4bOq0P9rfDFqdbf5BFgZUcmUwrgoeezU/4Aweda1/wB2zQAAAAASUVORK5CYII=", 0), caption: "Staff gauge at Barcs" },
  { _id: int(11), station_id: int(11), taken_on: new Date("2026-01-15"), photo: Binary.createFromBase64("iVBORw0KGgoAAAANSUhEUgAAAHgAAABQBAMAAAAgtay6AAAAHlBMVEX19fX61lyw1vCWxOhzqoxglkhGfV/IKCg8PDweMlrXcOZ5AAABKUlEQVR42u1YQQ6DIBAckKTX+gPjC0z4U7/gtT1668ea+ALiD3qth9IetIqCFbaJSVs2ETaE2ZWBAQKToBtHBAeZCOmswDNqZgXohgjWQ0EAN0a5Kdt6Un31Irn69nz09ZWSmU2qTdd2CaA972ng2xE4sQ/YZnsieFeW9DG3VdwA/5NtQQVKB7io13FJ4cqcFF3Ee+1mG9UInIHHO0LijNBWmGIH8LTVjiCXCVu8mCRyhW07qfdUybi2NxRGGrZvpz/ANjv4a78zQ22+v30Bsqb7rDEr4HWvXHQzzPv24HwMF+DGg45yYuhmIPGNm1mtAgC4wX6IG6eKMFU+knK6giwp5FFV4VPlJ6meZa3MVhGkI8Pn+T+8VvB89mQQAlZ2ZrKkAO57xDrtCZ7HWZ/gsp+TAAAAAElFTkSuQmCC", 0), caption: "Staff gauge at Győr" },
  { _id: int(13), station_id: int(13), taken_on: new Date("2026-06-03"), photo: Binary.createFromBase64("iVBORw0KGgoAAAANSUhEUgAAAHgAAABQBAMAAAAgtay6AAAAHlBMVEX19fX61lyw1vCWxOiqln1glkh9aVDIKCg8PDweMloesEYJAAABQElEQVR42u1YQWrDMBAcyYJc3R8Yv8CgP+ULvpbe/It8KJAXGP0gPTaBqj3I2LIlJ6sNmLTRguVBeLRid2ctJDT4JpHJSabcyxrUXM/WAD2XbMYhnWwxjdtGe9iweZUiOU/458zxXDpcbl/bAtO4bnsA10MojPKTsOuvd+Ajsm1RAm9sSQoCddeii5IpdulyA0wi79oW/yLaikvUEXJzus8rmpjnonErfp9Wa3skLsjTGaGIrnDpMOeO5PlsuIJeD9jqwaTQd6IdOiWnSufa3lAYae163qIfirbY0xXozKt5aqqOQGXc80RtqAcgq9uwwvLbgeydWhNg/tFxUmXNGMQbsApmFQBIL/opMKeKkSqKpKJQsSWFOqsqPVU0SQ1Rtr0/q5J05GFZ//XbCpKfenk1kEAOrzMUW1KApP7co/YL2+VaNq1qWLAAAAAASUVORK5CYII=", 0), caption: "Staff gauge at Makó" },
  { _id: int(14), station_id: int(14), taken_on: new Date("2025-12-09"), photo: Binary.createFromBase64("iVBORw0KGgoAAAANSUhEUgAAAHgAAABQBAMAAAAgtay6AAAAHlBMVEX19fX61lyw1vCWxOiMm6pglkhfbn3IKCg8PDweMlpR++TPAAABPElEQVR42u1Yy42DMBB9NpZyJR0gKkByT2mBa7Q3utiGVkoFyB1kj5uV1psDiPgH8cyBA/JImJHN81hv/MzIQoNvEgVMMrU+ZA1abmRrgJELNktDB1un3Zdt472OtUnu2+P/d07k2nvtubeF0052AfD7mSeM+jtY9c8V+MhctqiBM1uSIoCeegzZ4NAeQzkASeBT3+MQbCsuUCfA3e09rupSkatumvHvlmYbwwsYgF81QpWc4THAxy5gvzeeQa8TtlqYVPoN23HQ7FTpsrd3FMaZ9Ll/HItLvogmc7ZtLttfQGOm5yi15whANttug/DbGexUqAS3/Og4qbJmIXHDbaJeBQDSYZ/illQxUpUjqaSr2JJCW1RFT1WepGaW7ej2KpKOHF+2R7ytiOK04TUAARxfXSi2pACZWxkk7Qk5OVlBbPsDlwAAAABJRU5ErkJggg==", 0), caption: "Staff gauge at Csenger" },
  { _id: int(15), station_id: int(15), taken_on: new Date("2026-03-24"), photo: Binary.createFromBase64("iVBORw0KGgoAAAANSUhEUgAAAHgAAABQBAMAAAAgtay6AAAAHlBMVEX19fX61lyw1vCWxOiboHNglkhuc0bIKCg8PDweMlohLKwIAAABMklEQVR42u2YSw6CMBCG/5YmbvUGhBOQ9E5cga1xxyk8kYknINxAl2JidVGEIkU7syAa24R20vTrlHnApEKD3yQiTGqKTNSQKVdzDZiGCZu+Y8CN0y9qbTMafjVITqTl9248cTSL0bBUbBcArvszAKzJ8GUL7IRzavqxN4BY04+9KlFZmvHObRU/gCR4VZb8CPsmaysuqD1wfvzMJblPc5LbHW/H2djuwRd4qBES7w5thTHbw+PZ6Q563mCzhUmiP1h7qjTYVTrG9nKwKMLzwDYn8kINdgDSxj6x9rRF4bOknBVTvK7t4GzYjiDGHx3HVabpjfhGTCezCgCkY32KGF3FcFVISnlFxU4pZDGr6K4KS6nOyqZ2ZxUpjxxZZv9wWyGz4baADNdTzeyUAmRoWeFtD/RvWChaeuAjAAAAAElFTkSuQmCC", 0), caption: "Staff gauge at Gyula" },
]);

wd.maintenance_windows.insertMany([
  { _id: int(1), station_id: int(4), starts_at: new Date(now - 10 * DAY_MS), ends_at: new Date(now.getTime() + 5 * DAY_MS), note: "Sensor replacement" },
  { _id: int(2), station_id: int(5), starts_at: new Date(now - 60 * DAY_MS), ends_at: new Date(now - 58 * DAY_MS), note: "Gauge calibration" },
]);

const paks = wd.stations.findOne({ code: "DU004" });
wd.stations.updateOne({ _id: paks._id }, { $set: { status: "maintenance" } });
wd.station_audit.insertOne({
  _id: int(1),
  station_id: paks._id,
  changed_at: now,
  changed_by: "wds",
  old_row: paks,
  new_row: wd.stations.findOne({ _id: paks._id }),
});

// Szeged's alerts were handled.
wd.alerts.updateMany({ code: "TI001" }, { $set: { acknowledged: true } });

// On-demand materialized view.
wd.measurements.aggregate([
  {
    $group: {
      _id: { station_id: "$station_id", day: { $dateTrunc: { date: "$measured_at", unit: "day" } } },
      min_level_cm: { $min: "$level_cm" },
      max_level_cm: { $max: "$level_cm" },
      avg_level_cm: { $avg: "$level_cm" },
      avg_flow_m3s: { $avg: "$flow_m3s" },
      readings: { $sum: 1 },
    },
  },
  {
    $project: {
      _id: 0,
      station_id: "$_id.station_id",
      day: "$_id.day",
      min_level_cm: 1,
      max_level_cm: 1,
      avg_level_cm: { $round: ["$avg_level_cm", 1] },
      avg_flow_m3s: { $round: ["$avg_flow_m3s", 2] },
      readings: { $toInt: "$readings" },
    },
  },
  { $merge: { into: "daily_summary", on: ["station_id", "day"], whenMatched: "replace", whenNotMatched: "insert" } },
]);

// GridFS bucket: a small rating curve (level -> flow) for each Duna station.
for (const s of wd.stations.find({ river_id: 1 }).sort({ _id: 1 }).toArray()) {
  const rows = ["level_cm,flow_m3s"];
  for (let level = 0; level <= 1000; level += 100) rows.push(`${level},${round((level / 100) ** 1.6 * 285, 2)}`);
  const content = rows.join("\n") + "\n";
  const fileId = int(s._id);
  wd.rating_curves.files.insertOne({
    _id: fileId,
    length: content.length,
    chunkSize: 261120,
    uploadDate: now,
    filename: `${s.code}-rating-curve.csv`,
    metadata: { station_id: s._id, contentType: "text/csv" },
  });
  wd.rating_curves.chunks.insertOne({ files_id: fileId, n: int(0), data: BinData(0, Buffer.from(content).toString("base64")) });
}
wd.rating_curves.chunks.createIndex({ files_id: 1, n: 1 }, { unique: true });
wd.rating_curves.files.createIndex({ filename: 1, uploadDate: 1 });

// Views -----------------------------------------------------------------------

const statusExpr = (level, warning, alarm) => ({
  $switch: {
    branches: [
      { case: { $gte: [level, { $add: [alarm, 50] }] }, then: "red" },
      { case: { $gte: [level, alarm] }, then: "orange" },
      { case: { $gte: [level, warning] }, then: "yellow" },
    ],
    default: "green",
  },
});

wd.createView("latest_levels", "stations", [
  {
    $lookup: {
      from: "measurements",
      localField: "_id",
      foreignField: "station_id",
      pipeline: [{ $sort: { measured_at: -1 } }, { $limit: 1 }],
      as: "m",
    },
  },
  { $unwind: "$m" },
  { $lookup: { from: "rivers", localField: "river_id", foreignField: "_id", as: "r" } },
  { $unwind: "$r" },
  {
    $project: {
      _id: 0,
      code: 1,
      station: "$name",
      river: "$r.name",
      measured_at: "$m.measured_at",
      level_cm: "$m.level_cm",
      flow_m3s: "$m.flow_m3s",
      status: statusExpr("$m.level_cm", "$warning_level_cm", "$alarm_level_cm"),
    },
  },
  { $sort: { code: 1 } },
]);

wd.createView("open_alerts", "alerts", [
  { $match: { acknowledged: false } },
  { $lookup: { from: "stations", localField: "station_id", foreignField: "_id", as: "s" } },
  { $unwind: "$s" },
  { $project: { _id: 0, alert_no: "$_id", code: 1, station: "$s.name", raised_at: 1, level: 1, water_level_cm: 1 } },
]);

wd.createView("river_stations", "stations", [
  { $lookup: { from: "rivers", localField: "river_id", foreignField: "_id", as: "r" } },
  { $unwind: "$r" },
  { $group: { _id: "$r.name", stations: { $sum: 1 }, codes: { $push: "$code" } } },
  { $project: { _id: 0, river: "$_id", stations: 1, codes: 1 } },
  { $sort: { river: 1 } },
]);

// Roles and users -------------------------------------------------------------

wd.createRole({
  role: "hydro_readers",
  privileges: [{ resource: { db: "waterdata", collection: "" }, actions: ["find", "listCollections", "listIndexes", "collStats", "dbStats"] }],
  roles: [],
});
wd.createRole({
  role: "hydro_writers",
  privileges: [
    { resource: { db: "waterdata", collection: "measurements" }, actions: ["insert", "update", "remove"] },
    { resource: { db: "waterdata", collection: "alerts" }, actions: ["insert", "update", "remove"] },
  ],
  roles: ["hydro_readers"],
});
wd.createUser({ user: "analyst", pwd: PASSWORD, roles: ["hydro_readers"] });

print(
  `waterdata: ${wd.measurements.countDocuments()} measurements, ${wd.alerts.countDocuments()} alerts, ` +
    `${wd.daily_summary.countDocuments()} daily summaries`
);
