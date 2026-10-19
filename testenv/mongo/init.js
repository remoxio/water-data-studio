// Sample data, loaded by the server image on its first start.
db = db.getSiblingDB("wds");
db.stations.insertMany([
  { _id: 1, name: "Budapest", river: "Duna", level_cm: 412.5, tags: ["main", "eu"], measured: new Date("2026-10-01T06:00:00Z") },
  { _id: 2, name: "Szeged", river: "Tisza", level_cm: null, tags: [], measured: new Date("2026-10-01T06:00:00Z") },
  { _id: 3, name: "Győr", river: "Rába", level_cm: 288, measured: new Date("2026-10-01T06:00:00Z") },
]);
