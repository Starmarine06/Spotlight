//! Table-driven unit converter: "10 ft to m", "5 km in miles", "72 f to c", "2.5 gb to mb".

use super::calc::format_number;

/// (category, label, factor to the category base unit, aliases separated by spaces)
const UNITS: &[(&str, &str, f64, &str)] = &[
    ("length", "mm", 0.001, "millimeter millimeters millimetre millimetres"),
    ("length", "cm", 0.01, "centimeter centimeters centimetre centimetres"),
    ("length", "m", 1.0, "meter meters metre metres"),
    ("length", "km", 1000.0, "kilometer kilometers kilometre kilometres"),
    ("length", "in", 0.0254, "inch inches \""),
    ("length", "ft", 0.3048, "foot feet"),
    ("length", "yd", 0.9144, "yard yards"),
    ("length", "mi", 1609.344, "mile miles"),
    ("length", "nmi", 1852.0, "nauticalmile nauticalmiles"),
    ("mass", "mg", 1e-6, "milligram milligrams"),
    ("mass", "g", 0.001, "gram grams"),
    ("mass", "kg", 1.0, "kilogram kilograms kilo kilos"),
    ("mass", "t", 1000.0, "tonne tonnes metricton"),
    ("mass", "oz", 0.028349523125, "ounce ounces"),
    ("mass", "lb", 0.45359237, "lbs pound pounds"),
    ("mass", "st", 6.35029318, "stone stones"),
    ("volume", "ml", 0.001, "milliliter milliliters millilitre millilitres"),
    ("volume", "l", 1.0, "liter liters litre litres"),
    ("volume", "tsp", 0.00492892159375, "teaspoon teaspoons"),
    ("volume", "tbsp", 0.01478676478125, "tablespoon tablespoons"),
    ("volume", "fl oz", 0.0295735295625, "floz fluidounce fluidounces"),
    ("volume", "cup", 0.2365882365, "cups"),
    ("volume", "pt", 0.473176473, "pint pints"),
    ("volume", "qt", 0.946352946, "quart quarts"),
    ("volume", "gal", 3.785411784, "gallon gallons"),
    ("speed", "m/s", 1.0, "mps"),
    ("speed", "km/h", 1.0 / 3.6, "kmh kph kmph"),
    ("speed", "mph", 0.44704, "mi/h"),
    ("speed", "kn", 0.514444, "knot knots kt"),
    ("speed", "ft/s", 0.3048, "fps"),
    ("data", "bit", 0.125, "bits"),
    ("data", "B", 1.0, "byte bytes"),
    ("data", "KB", 1024.0, "kib kilobyte kilobytes"),
    ("data", "MB", 1048576.0, "mib megabyte megabytes"),
    ("data", "GB", 1073741824.0, "gib gigabyte gigabytes"),
    ("data", "TB", 1099511627776.0, "tib terabyte terabytes"),
    ("time", "ms", 0.001, "millisecond milliseconds"),
    ("time", "s", 1.0, "sec secs second seconds"),
    ("time", "min", 60.0, "mins minute minutes"),
    ("time", "h", 3600.0, "hr hrs hour hours"),
    ("time", "d", 86400.0, "day days"),
    ("time", "wk", 604800.0, "week weeks"),
    ("time", "yr", 31557600.0, "year years"),
    ("area", "m²", 1.0, "m2 sqm squaremeter squaremeters"),
    ("area", "km²", 1e6, "km2 sqkm"),
    ("area", "ft²", 0.09290304, "ft2 sqft squarefoot squarefeet"),
    ("area", "yd²", 0.83612736, "yd2 sqyd"),
    ("area", "ha", 10000.0, "hectare hectares"),
    ("area", "acre", 4046.8564224, "acres"),
];

pub struct Conversion {
    pub result: String,
    pub copy: String,
    pub from: String,
}

fn unit(name: &str) -> Option<&'static (&'static str, &'static str, f64, &'static str)> {
    let compact: String = name.split_whitespace().collect();
    [name, compact.as_str()].iter().find_map(|n| {
        UNITS.iter().find(|u| u.1.to_lowercase() == *n || u.3.split(' ').any(|a| a == *n))
    })
}

fn temp(name: &str) -> Option<char> {
    match name {
        "c" | "°c" | "celsius" | "centigrade" => Some('c'),
        "f" | "°f" | "fahrenheit" => Some('f'),
        "k" | "kelvin" => Some('k'),
        _ => None,
    }
}

fn temp_label(t: char) -> String {
    if t == 'k' {
        "K".into()
    } else {
        format!("°{}", t.to_ascii_uppercase())
    }
}

/// Rounds to 8 significant digits.
fn fmt(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    let mag = v.abs().log10().floor() as i32;
    let scale = 10f64.powi(7 - mag);
    format_number((v * scale).round() / scale)
}

pub fn convert(query: &str) -> Option<Conversion> {
    let q = query.trim().to_lowercase();
    // Split at the rightmost connector so "5 in to cm" works.
    let (left, to) = [" to ", " in ", " into ", " as ", " -> ", " = "]
        .iter()
        .filter_map(|sep| q.rfind(sep).map(|i| (i, sep.len())))
        .max_by_key(|&(i, _)| i)
        .map(|(i, n)| (q[..i].trim(), q[i + n..].trim()))?;

    let number_end = left
        .char_indices()
        .find(|&(i, c)| {
            let sign = i == 0 && (c == '-' || c == '+');
            let exponent = c == 'e' && left[i + 1..].starts_with(|d: char| d.is_ascii_digit() || d == '-' || d == '+');
            let exp_sign = (c == '-' || c == '+') && i > 0 && left[..i].ends_with('e');
            !(sign || exponent || exp_sign || c.is_ascii_digit() || c == '.' || c == ',')
        })
        .map_or(left.len(), |(i, _)| i);
    let value: f64 = left[..number_end].replace(',', "").parse().ok()?;
    let from = left[number_end..].trim();
    if from.is_empty() || to.is_empty() {
        return None;
    }

    if let (Some(a), Some(b)) = (temp(from), temp(to)) {
        let celsius = match a {
            'c' => value,
            'f' => (value - 32.0) * 5.0 / 9.0,
            _ => value - 273.15,
        };
        let out = match b {
            'c' => celsius,
            'f' => celsius * 9.0 / 5.0 + 32.0,
            _ => celsius + 273.15,
        };
        return Some(Conversion {
            result: format!("{} {}", fmt(out), temp_label(b)),
            copy: fmt(out),
            from: format!("{} {}", fmt(value), temp_label(a)),
        });
    }

    let (a, b) = (unit(from)?, unit(to)?);
    if a.0 != b.0 {
        return None;
    }
    let out = value * a.2 / b.2;
    Some(Conversion {
        result: format!("{} {}", fmt(out), b.1),
        copy: fmt(out),
        from: format!("{} {}", fmt(value), a.1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(q: &str) -> String {
        convert(q).map(|c| c.result).unwrap_or_else(|| "none".into())
    }

    #[test]
    fn conversions() {
        assert_eq!(r("10 ft to m"), "3.048 m");
        assert_eq!(r("72 f to c"), "22.222222 °C");
        assert_eq!(r("2.5 gb to mb"), "2560 MB");
        assert_eq!(r("5 in to cm"), "12.7 cm");
        assert_eq!(r("5 km in miles"), "3.106856 mi");
        assert_eq!(r("10 kg to m"), "none");
        assert_eq!(r("hello to world"), "none");
    }
}
