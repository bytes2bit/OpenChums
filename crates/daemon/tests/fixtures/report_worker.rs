//! Windows test worker for the synthetic report fixtures. Built as a standalone executable.
use std::{collections::BTreeMap, fs, process::ExitCode};

fn read(path: &str) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("Could not read {path}: {e}"))
}

fn write(path: &str, text: String) -> Result<(), String> {
    fs::write(path, text).map_err(|e| format!("Could not write {path}: {e}"))
}

fn quantity(text: &str) -> Result<i64, String> {
    if text.is_empty() || text.len() > 9 || !text.bytes().all(|c| c.is_ascii_digit()) {
        return Err(format!("{text:?} is not a whole quantity of zero or more."));
    }
    text.parse()
        .map_err(|_| format!("Invalid quantity {text:?}."))
}

fn movement(line: &str) -> Result<(&str, &str, i64, i64), String> {
    let fields: Vec<_> = line.split(',').collect();
    let [date, item, incoming, outgoing] = fields.as_slice() else {
        return Err("A movement must have four fields.".into());
    };
    if item.is_empty() || *item == "TOTAL" {
        return Err(format!("Invalid item name {item:?}."));
    }
    Ok((date, item, quantity(incoming)?, quantity(outgoing)?))
}

fn row(period: &str, item: &str, (incoming, outgoing): (i64, i64)) -> String {
    format!(
        "{period},{item},{incoming},{outgoing},{}\n",
        incoming - outgoing
    )
}

fn report_rows(input: &str, day: &str) -> Result<(String, String), String> {
    let mut items = BTreeMap::<&str, (i64, i64)>::new();
    for line in input.lines().skip(1) {
        let (_, name, incoming, outgoing) = movement(line)?;
        let item = items.entry(name).or_default();
        item.0 += incoming;
        item.1 += outgoing;
    }
    let mut csv = String::from("period,item,in,out,net\n");
    let mut anomalies = String::new();
    let mut total = (0, 0);
    for (item, amounts) in &items {
        let (incoming, outgoing) = *amounts;
        total.0 += incoming;
        total.1 += outgoing;
        csv.push_str(&row(day, item, *amounts));
        if outgoing > incoming {
            anomalies.push_str(&format!(
                "{item}: {} more out than in (in {incoming}, out {outgoing})\n",
                outgoing - incoming
            ));
        }
    }
    csv.push_str(&row(day, "TOTAL", total));
    if items.is_empty() {
        anomalies = format!("No movements were recorded for {day}.\n");
    } else if anomalies.is_empty() {
        anomalies = "No anomalies.\n".into();
    }
    Ok((csv, anomalies))
}

fn stock_total(input: &str) -> Result<i64, String> {
    input.lines().skip(1).try_fold(0, |sum, line| {
        let (_, count) = line
            .split_once(',')
            .ok_or("Expected an item and its quantity.")?;
        Ok(sum + quantity(count)?)
    })
}

fn run(args: &[String]) -> Result<(), String> {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["columns", path] => {
            if read(path)?.lines().next() != Some("date,item,in,out") {
                return Err("The movements file must start with date,item,in,out.".into());
            }
            Ok(())
        }
        ["values", path] => {
            for line in read(path)?.lines().skip(1) {
                movement(line)?;
            }
            Ok(())
        }
        ["period", path, period] => {
            let period = read(period)?;
            let period = period.lines().next().ok_or("The report needs a date.")?;
            for (index, line) in read(path)?.lines().enumerate().skip(1) {
                let (date, _, _, _) = movement(line)?;
                if date != period {
                    return Err(format!(
                        "line {} is dated {date}, but the report is for {period}",
                        index + 1
                    ));
                }
            }
            Ok(())
        }
        ["report", input, period, report, anomalies] => {
            let (csv, notes) = report_rows(&read(input)?, read(period)?.trim())?;
            write(report, csv)?;
            write(anomalies, notes)
        }
        ["totals", input, period, report] => {
            let day = read(period)?;
            let total =
                read(input)?
                    .lines()
                    .skip(1)
                    .try_fold((0, 0), |(sum_in, sum_out), line| {
                        let (_, _, incoming, outgoing) = movement(line)?;
                        Ok::<_, String>((sum_in + incoming, sum_out + outgoing))
                    })?;
            let report = read(report)?;
            let expected = row(day.trim(), "TOTAL", total);
            if !report.ends_with(&expected) {
                return Err("The report totals do not reconcile with the movements.".into());
            }
            Ok(())
        }
        ["stock", input, report, offset] => {
            let total = stock_total(&read(input)?)? - quantity(offset)?;
            write(report, format!("item,qty\ntotal,{total}\n"))
        }
        ["stock-totals", input, report] => {
            let input = stock_total(&read(input)?)?;
            let report = read(report)?;
            let output = report
                .lines()
                .last()
                .and_then(|line| line.strip_prefix("total,"))
                .ok_or("The report has no total.")?;
            if quantity(output)? != input {
                return Err(format!(
                    "report total {output} does not match input total {input}"
                ));
            }
            Ok(())
        }
        _ => Err("Unknown test worker arguments.".into()),
    }
}

fn main() -> ExitCode {
    match run(&std::env::args().skip(1).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            println!("{reason}");
            ExitCode::FAILURE
        }
    }
}
