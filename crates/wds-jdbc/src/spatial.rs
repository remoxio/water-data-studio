//! Spatial values as WKT, `POINT(19.04 47.5)`, where drivers hand them on
//! as bytes: MySQL's and MariaDB's are an SRID then WKB, PostGIS's are
//! hex EWKB; SQL Server's driver writes them itself.

/// How a result's spatial column is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Spatial {
    /// The bytes: an SRID of four bytes, then WKB.
    SridWkb,
    /// The string: hex EWKB.
    HexEwkb,
    /// The driver's own geometry or geography, which writes WKT.
    SqlServer { geography: bool },
}

const KINDS: [&str; 10] = [
    "geometry",
    "geography",
    "point",
    "linestring",
    "polygon",
    "multipoint",
    "multilinestring",
    "multipolygon",
    "geometrycollection",
    "geomcollection",
];

/// How the column of `type_name` is read from the result set of the
/// driver class `result_set`; `None` for a column that is not spatial.
pub(crate) fn spatial(result_set: &str, type_name: &str) -> Option<Spatial> {
    let kind = type_name.to_lowercase();
    if !KINDS.contains(&kind.as_str()) {
        return None;
    }
    if result_set.starts_with("com.mysql.") || result_set.starts_with("org.mariadb.") {
        Some(Spatial::SridWkb)
    } else if result_set.starts_with("org.postgresql.") {
        Some(Spatial::HexEwkb)
    } else if result_set.starts_with("com.microsoft.sqlserver.") {
        Some(Spatial::SqlServer {
            geography: kind == "geography",
        })
    } else {
        None
    }
}

/// The WKT of hex EWKB.
pub(crate) fn hex_wkt(hex: &str) -> Option<String> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    wkt(&bytes)
}

/// The WKT of WKB, ISO or extended (EWKB).
pub(crate) fn wkt(wkb: &[u8]) -> Option<String> {
    let mut reader = Reader { bytes: wkb, at: 0 };
    let text = reader.geometry()?;
    (reader.at == wkb.len()).then_some(text)
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let taken = self.bytes.get(self.at..self.at + n)?;
        self.at += n;
        Some(taken)
    }

    fn u32(&mut self, little: bool) -> Option<u32> {
        let bytes: [u8; 4] = self.take(4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    }

    fn f64(&mut self, little: bool) -> Option<f64> {
        let bytes: [u8; 8] = self.take(8)?.try_into().ok()?;
        Some(if little {
            f64::from_le_bytes(bytes)
        } else {
            f64::from_be_bytes(bytes)
        })
    }

    fn geometry(&mut self) -> Option<String> {
        let (kind, dims, little) = self.header()?;
        let name = match kind {
            1 => "POINT",
            2 => "LINESTRING",
            3 => "POLYGON",
            4 => "MULTIPOINT",
            5 => "MULTILINESTRING",
            6 => "MULTIPOLYGON",
            7 => "GEOMETRYCOLLECTION",
            _ => return None,
        };
        let body = match kind {
            1 => self.point(dims, little)?,
            2 => self.points(dims, little)?,
            3 => self.rings(dims, little)?,
            _ => {
                let count = self.u32(little)?;
                let parts = (0..count)
                    .map(|_| match kind {
                        // A collection's parts say what they are.
                        7 => self.geometry(),
                        _ => {
                            let (part, dims, little) = self.header()?;
                            match part {
                                1 => self.point(dims, little),
                                2 => self.points(dims, little),
                                3 => self.rings(dims, little),
                                _ => None,
                            }
                        }
                    })
                    .collect::<Option<Vec<String>>>()?;
                match parts.is_empty() {
                    true => "EMPTY".to_owned(),
                    false => format!("({})", parts.join(",")),
                }
            }
        };
        Some(match body.as_str() {
            "EMPTY" => format!("{name} EMPTY"),
            _ => format!("{name}{body}"),
        })
    }

    /// The byte order, then the kind and its dimensions, past an EWKB
    /// SRID.
    fn header(&mut self) -> Option<(u32, usize, bool)> {
        let little = *self.take(1)?.first()? == 1;
        let code = self.u32(little)?;
        let mut dims = 2;
        if code & 0x8000_0000 != 0 {
            dims += 1;
        }
        if code & 0x4000_0000 != 0 {
            dims += 1;
        }
        if code & 0x2000_0000 != 0 {
            self.u32(little)?;
        }
        let iso = code & 0x0fff_ffff;
        dims += match iso / 1000 {
            1 | 2 => 1,
            3 => 2,
            _ => 0,
        };
        Some((iso % 1000, dims, little))
    }

    /// `(x y)`, or `EMPTY` for NaN.
    fn point(&mut self, dims: usize, little: bool) -> Option<String> {
        let coordinates = self.coordinates(dims, little)?;
        Some(match coordinates.as_str() {
            "EMPTY" => coordinates,
            _ => format!("({coordinates})"),
        })
    }

    fn coordinates(&mut self, dims: usize, little: bool) -> Option<String> {
        let values = (0..dims)
            .map(|_| self.f64(little))
            .collect::<Option<Vec<f64>>>()?;
        if values.iter().all(|v| v.is_nan()) {
            return Some("EMPTY".to_owned());
        }
        let values: Vec<String> = values.iter().map(|v| v.to_string()).collect();
        Some(values.join(" "))
    }

    fn points(&mut self, dims: usize, little: bool) -> Option<String> {
        let count = self.u32(little)?;
        if count == 0 {
            return Some("EMPTY".to_owned());
        }
        let points = (0..count)
            .map(|_| self.coordinates(dims, little))
            .collect::<Option<Vec<String>>>()?;
        Some(format!("({})", points.join(",")))
    }

    fn rings(&mut self, dims: usize, little: bool) -> Option<String> {
        let count = self.u32(little)?;
        if count == 0 {
            return Some("EMPTY".to_owned());
        }
        let rings = (0..count)
            .map(|_| self.points(dims, little))
            .collect::<Option<Vec<String>>>()?;
        Some(format!("({})", rings.join(",")))
    }
}

#[cfg(test)]
mod tests {
    use super::{hex_wkt, wkt};

    fn point(x: f64, y: f64) -> Vec<u8> {
        let mut wkb = vec![1];
        wkb.extend(1u32.to_le_bytes());
        wkb.extend(x.to_le_bytes());
        wkb.extend(y.to_le_bytes());
        wkb
    }

    #[test]
    fn points_and_collections_read_as_wkt() {
        assert_eq!(
            wkt(&point(19.04, 47.5)).as_deref(),
            Some("POINT(19.04 47.5)")
        );
        let mut multi = vec![1];
        multi.extend(4u32.to_le_bytes());
        multi.extend(2u32.to_le_bytes());
        multi.extend(point(1.0, 2.0));
        multi.extend(point(3.0, 4.0));
        assert_eq!(wkt(&multi).as_deref(), Some("MULTIPOINT((1 2),(3 4))"));
        let mut polygon = vec![0];
        polygon.extend(3u32.to_be_bytes());
        polygon.extend(1u32.to_be_bytes());
        polygon.extend(4u32.to_be_bytes());
        for (x, y) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 0.0)] {
            polygon.extend(f64::to_be_bytes(x));
            polygon.extend(f64::to_be_bytes(y));
        }
        assert_eq!(wkt(&polygon).as_deref(), Some("POLYGON((0 0,1 0,1 1,0 0))"));
        assert_eq!(
            wkt(&point(f64::NAN, f64::NAN)).as_deref(),
            Some("POINT EMPTY")
        );
        assert_eq!(wkt(&[1, 2]), None);
    }

    #[test]
    fn postgis_hex_ewkb_reads_as_wkt() {
        // SRID 4326, POINT(19.04 47.5).
        let hex = "0101000020E61000000AD7A3703D0A33400000000000C04740";
        assert_eq!(hex_wkt(hex).as_deref(), Some("POINT(19.04 47.5)"));
    }
}
