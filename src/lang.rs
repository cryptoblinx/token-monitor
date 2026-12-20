//! The two UI languages. Everything the user can read lives here as plain text, so the rest
//! of the program only picks a `Lang` once (from `--lang`) and passes it along.
//!
//! Texts that carry values are templates with `{name}` placeholders, filled with [`fill`].
//! Category names are not here: they come from `etc/categories.json` (or its override file).

/// Language of everything the program prints.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    En,
    Es,
}

impl Lang {
    /// Reads the value of `--lang` (`en` or `es`, any case).
    pub fn parse(value: &str) -> Option<Lang> {
        match value.to_ascii_lowercase().as_str() {
            "en" => Some(Lang::En),
            "es" => Some(Lang::Es),
            _ => None,
        }
    }

    pub fn texts(self) -> &'static Texts {
        match self {
            Lang::En => &EN,
            Lang::Es => &ES,
        }
    }

    /// Thousands separator: "," in English, "." in Spanish.
    pub fn thousands_mark(self) -> char {
        match self {
            Lang::En => ',',
            Lang::Es => '.',
        }
    }

    /// A number with a fixed count of decimals, written the way the language writes it.
    pub fn decimal(self, value: f64, decimals: usize) -> String {
        let text = format!("{value:.decimals$}");
        match self {
            Lang::En => text,
            Lang::Es => text.replace('.', ","),
        }
    }
}

/// Replaces every `{key}` of the template with its value.
pub fn fill(template: &str, values: &[(&str, &str)]) -> String {
    values
        .iter()
        .fold(template.to_string(), |text, (key, value)| {
            text.replace(&format!("{{{key}}}"), value)
        })
}

pub struct Texts {
    // ----- header -----
    pub title: &'static str,
    pub subtitle: &'static str,
    pub plan_heading: &'static str,
    /// Written after a number: " %" in Spanish, "%" in English.
    pub percent_suffix: &'static str,
    pub plan_not_calibrated: &'static str,
    /// `{time}`
    pub plan_resets_in: &'static str,
    pub window_label: &'static str,
    pub tabs: [&'static str; 5],
    pub windows: [&'static str; 3],
    pub api_no_key_line: &'static str,
    pub api_loading_line: &'static str,
    /// `{why}`
    pub api_failed_line: &'static str,
    pub api_heading: &'static str,
    /// `{today}`, `{month}`
    pub api_ready_line: &'static str,
    // ----- tables -----
    pub col_tokens: &'static str,
    pub col_cache: &'static str,
    pub col_cost: &'static str,
    pub col_rate: &'static str,
    pub col_session: &'static str,
    pub col_job: &'static str,
    pub col_purpose: &'static str,
    pub col_model: &'static str,
    /// `{time}`
    pub quiet_for: &'static str,
    pub nothing_here: &'static str,
    pub no_phase: &'static str,
    pub no_known_price: &'static str,
    /// What the API report calls a spend that has no model.
    pub other_model: &'static str,
    // ----- API tab -----
    /// `{today}`, `{month}`
    pub api_body_ready: &'static str,
    pub api_by_model: &'static str,
    pub api_need_key: &'static str,
    pub api_key_hint: &'static str,
    pub api_querying: &'static str,
    /// `{why}`
    pub api_body_failed: &'static str,
    // ----- footer and live screen -----
    /// `{pct}`
    pub footer_loading: &'static str,
    /// `{sessions}`, `{days}`, `{age}`
    pub footer_keys: &'static str,
    pub reading_sessions: &'static str,
    pub small_window: &'static str,
    // ----- fallback labels -----
    pub unnamed_session: &'static str,
    /// `{folder}`
    pub session_in: &'static str,
    // ----- API errors -----
    pub api_err_bad_response: &'static str,
    pub api_err_bad_amount: &'static str,
    pub api_err_no_curl: &'static str,
    pub api_err_curl_rejected: &'static str,
    pub api_err_curl_failed: &'static str,
    pub api_err_no_answer: &'static str,
    pub api_err_bad_key: &'static str,
    /// `{code}`
    pub api_err_status: &'static str,
    // ----- command line -----
    pub usage: &'static str,
    /// `{option}`
    pub err_unknown_option: &'static str,
    /// `{flag}`
    pub err_needs_value: &'static str,
    /// `{flag}`
    pub err_needs_number: &'static str,
    /// `{flag}`
    pub err_tab_values: &'static str,
    /// `{flag}`
    pub err_window_values: &'static str,
    pub err_lang_values: &'static str,
    pub err_once_and_frame: &'static str,
    pub err_view_flags_need_frame: &'static str,
    pub err_days_min: &'static str,
    /// `{flag}`
    pub err_percent_range: &'static str,
    pub err_reset_at: &'static str,
    pub err_no_user_dir: &'static str,
    pub err_no_local_appdata: &'static str,
    pub err_no_program_dir: &'static str,
    /// `{cost}`, `{percent}`, `{cap}`
    pub calibrated: &'static str,
    /// `{error}`
    pub calibrate_save_failed: &'static str,
    pub calibrate_impossible: &'static str,
    /// `{when}`
    pub reset_saved: &'static str,
    /// `{error}`
    pub reset_save_failed: &'static str,
    /// `{error}`
    pub serialize_failed: &'static str,
    pub live_needs_console: &'static str,
    /// `{error}`
    pub screen_error: &'static str,
}

const EN_USAGE: &str = "token-monitor - Claude token spend screen, read-only\n\n\
Usage: token-monitor [--lang en|es] [--days N] [--reset-at TIME]\n\
\x20                    [--once | --frame [--tab T] [--window W] | --calibrate PCT]\n\n\
  (no options)     live screen: arrows change tab, t/w/m pick the window, q quits\n\
  --lang L         screen language: en (default) or es\n\
  --days N         days of history to read (default 30)\n\
  --once           print a JSON snapshot and exit (for tests)\n\
  --frame          print the screen as text and exit\n\
  --tab T          with --frame: sessions, jobs, purposes, models or api\n\
  --window W       with --frame: today, week or 30d\n\
  --calibrate PCT  tell it the weekly % shown in the app and it learns what 100 % is\n\
  --reset-at TIME  set the moment the weekly allowance resets, ISO 8601 with a zone,\n\
\x20                  e.g. 2026-12-25T13:00:00Z (saved in plan.json)\n\n\
The Spanish flags --pestana, --ventana and --calibrar work too.\n\
Console admin key (optional): environment variable ANTHROPIC_ADMIN_KEY.\n";

const ES_USAGE: &str = "token-monitor - pantalla de gasto de tokens de Claude, solo lectura\n\n\
Uso: token-monitor [--lang en|es] [--days N] [--reset-at HORA]\n\
\x20                  [--once | --frame [--pestana P] [--ventana V] | --calibrar PCT]\n\n\
  (sin opciones)   pantalla viva: flechas cambian de pestaña, h/s/m ventana, q salir\n\
  --lang L         idioma de la pantalla: en (por defecto) o es\n\
  --days N         dias de historial a leer (por defecto 30)\n\
  --once           imprime una foto en JSON y termina (para pruebas)\n\
  --frame          imprime la pantalla como texto y termina\n\
  --pestana P      con --frame: sesiones, trabajo, para-que, modelos o api\n\
  --ventana V      con --frame: hoy, semana o 30dias\n\
  --calibrar PCT   dile el % de la semana que ves en la app y aprende cuanto es el 100 %\n\
  --reset-at HORA  fija cuando se reinicia la semana, ISO 8601 con zona,\n\
\x20                  p. ej. 2026-12-25T13:00:00Z (se guarda en plan.json)\n\n\
Tambien valen --tab, --window y --calibrate (en ingles).\n\
Clave de administrador de la consola (opcional): variable ANTHROPIC_ADMIN_KEY.\n";

static EN: Texts = Texts {
    title: " Claude spend",
    subtitle: "what each thing costs, at API prices",
    plan_heading: " Subscription, this week  ",
    percent_suffix: "%",
    plan_not_calibrated: "not calibrated (use --calibrate with the % you see in the app)",
    plan_resets_in: "   resets in {time}",
    window_label: "  window: ",
    tabs: ["Sessions", "By job", "By purpose", "Models", "API"],
    windows: ["Today", "Week", "30 days"],
    api_no_key_line: " Console API: admin key missing (variable ANTHROPIC_ADMIN_KEY)",
    api_loading_line: " Console API: querying…",
    api_failed_line: " Console API: could not read ({why})",
    api_heading: " Console API   ",
    api_ready_line: "today {today} · this month {month}",
    col_tokens: "Tokens",
    col_cache: "Cache",
    col_cost: "Cost",
    col_rate: "Now (per minute)",
    col_session: "Session",
    col_job: "Job",
    col_purpose: "Purpose",
    col_model: "Model",
    quiet_for: "  quiet for {time}",
    nothing_here: "   Nothing in this window yet.",
    no_phase: "(no phase)",
    no_known_price: "  (no known price)",
    other_model: "other",
    api_body_ready: "   Today {today}   ·   this month {month}",
    api_by_model: "   By model, this month:",
    api_need_key: "   To see the API spend you need an admin key from the Anthropic console.",
    api_key_hint: "   Set it as the environment variable ANTHROPIC_ADMIN_KEY; the program never writes it anywhere.",
    api_querying: "   Querying the console…",
    api_body_failed: "   Could not read the API spend: {why}",
    footer_loading: " Reading the history… {pct}  (figures grow meanwhile)",
    footer_keys: " ←→ tab · t today · w week · m 30 days · ↑↓ move · r refresh · q quit   {sessions} sessions · {days} days · {age} s ago",
    reading_sessions: "Reading sessions…",
    small_window: "Window too small: make it bigger. (q to quit)",
    unnamed_session: "Unnamed session",
    session_in: "Session in {folder}",
    api_err_bad_response: "invalid response",
    api_err_bad_amount: "invalid amount",
    api_err_no_curl: "could not run curl",
    api_err_curl_rejected: "curl did not accept the request",
    api_err_curl_failed: "curl failed",
    api_err_no_answer: "no answer",
    api_err_bad_key: "the key is not valid or is not an admin key",
    api_err_status: "the console answered {code}",
    usage: EN_USAGE,
    err_unknown_option: "unknown option: {option}",
    err_needs_value: "{flag} needs a value",
    err_needs_number: "{flag} needs a number",
    err_tab_values: "{flag}: sessions, jobs, purposes, models or api",
    err_window_values: "{flag}: today, week or 30d",
    err_lang_values: "--lang: en or es",
    err_once_and_frame: "--once and --frame cannot be used together",
    err_view_flags_need_frame: "--tab and --window only work together with --frame",
    err_days_min: "--days needs at least 1",
    err_percent_range: "{flag} needs a percentage between 1 and 100",
    err_reset_at: "--reset-at needs an ISO 8601 date and time with a zone, e.g. 2026-12-25T13:00:00Z",
    err_no_user_dir: "cannot find the user folder",
    err_no_local_appdata: "cannot find LOCALAPPDATA",
    err_no_program_dir: "the program has no folder",
    calibrated: "Calibrated: this week stands at {cost} and the app says {percent}%, so 100% is about {cap}.",
    calibrate_save_failed: "could not save the calibration: {error}",
    calibrate_impossible: "cannot calibrate: there is no measured spend this week or the percentage is not valid",
    reset_saved: "Weekly reset set to {when} (UTC).",
    reset_save_failed: "could not save the reset time: {error}",
    serialize_failed: "could not serialize: {error}",
    live_needs_console: "The live screen needs a console. Use --frame (text) or --once (JSON) to redirect the output.",
    screen_error: "screen error: {error}",
};

static ES: Texts = Texts {
    title: " Gasto de Claude",
    subtitle: "lo que cuesta cada cosa, a precios de API",
    plan_heading: " Suscripción, esta semana  ",
    percent_suffix: " %",
    plan_not_calibrated: "sin calibrar (usa --calibrar con el % que ves en la app)",
    plan_resets_in: "   se reinicia en {time}",
    window_label: "  ventana: ",
    tabs: ["Sesiones", "Por trabajo", "Para qué", "Modelos", "API"],
    windows: ["Hoy", "Semana", "30 días"],
    api_no_key_line: " API de la consola: falta la clave de administrador (variable ANTHROPIC_ADMIN_KEY)",
    api_loading_line: " API de la consola: consultando…",
    api_failed_line: " API de la consola: no se pudo leer ({why})",
    api_heading: " API de la consola   ",
    api_ready_line: "hoy {today} · este mes {month}",
    col_tokens: "Tokens",
    col_cache: "Caché",
    col_cost: "Coste",
    col_rate: "Ahora (por minuto)",
    col_session: "Sesión",
    col_job: "Trabajo",
    col_purpose: "Para qué",
    col_model: "Modelo",
    quiet_for: "  quieta hace {time}",
    nothing_here: "   Nada en esta ventana todavía.",
    no_phase: "(sin fase)",
    no_known_price: "  (sin precio conocido)",
    other_model: "otros",
    api_body_ready: "   Hoy {today}   ·   este mes {month}",
    api_by_model: "   Por modelo, este mes:",
    api_need_key: "   Para ver el gasto de la API hace falta una clave de administrador de la consola de Anthropic.",
    api_key_hint: "   Se pone como variable de entorno ANTHROPIC_ADMIN_KEY; el programa nunca la escribe en ningún sitio.",
    api_querying: "   Consultando la consola…",
    api_body_failed: "   No se pudo leer el gasto de la API: {why}",
    footer_loading: " Leyendo el historial… {pct}  (las cifras crecen mientras tanto)",
    footer_keys: " ←→ pestaña · h hoy · s semana · m 30 días · ↑↓ mover · r actualizar · q salir   {sessions} sesiones · {days} días · hace {age} s",
    reading_sessions: "Leyendo las sesiones…",
    small_window: "Ventana pequeña: agrándala. (q para salir)",
    unnamed_session: "Sesión sin nombre",
    session_in: "Sesión en {folder}",
    api_err_bad_response: "respuesta no válida",
    api_err_bad_amount: "importe no válido",
    api_err_no_curl: "no se pudo ejecutar curl",
    api_err_curl_rejected: "curl no aceptó la petición",
    api_err_curl_failed: "curl falló",
    api_err_no_answer: "sin respuesta",
    api_err_bad_key: "la clave no vale o no es de administrador",
    api_err_status: "la consola respondió {code}",
    usage: ES_USAGE,
    err_unknown_option: "opcion desconocida: {option}",
    err_needs_value: "{flag} necesita un valor",
    err_needs_number: "{flag} necesita un numero",
    err_tab_values: "{flag}: sesiones, trabajo, para-que, modelos o api",
    err_window_values: "{flag}: hoy, semana o 30dias",
    err_lang_values: "--lang: en o es",
    err_once_and_frame: "--once y --frame no se pueden usar a la vez",
    err_view_flags_need_frame: "--pestana y --ventana solo se usan junto con --frame",
    err_days_min: "--days necesita al menos 1",
    err_percent_range: "{flag} necesita un porcentaje entre 1 y 100",
    err_reset_at: "--reset-at necesita una fecha y hora ISO 8601 con zona, p. ej. 2026-12-25T13:00:00Z",
    err_no_user_dir: "no encuentro la carpeta del usuario",
    err_no_local_appdata: "no encuentro LOCALAPPDATA",
    err_no_program_dir: "sin carpeta del programa",
    calibrated: "Calibrado: esta semana va {cost} y la app dice {percent} %, así que el 100 % son unos {cap}.",
    calibrate_save_failed: "no se pudo guardar la calibración: {error}",
    calibrate_impossible: "no se puede calibrar: esta semana no hay gasto medido o el porcentaje no es válido",
    reset_saved: "Reinicio semanal fijado a {when} (UTC).",
    reset_save_failed: "no se pudo guardar la hora de reinicio: {error}",
    serialize_failed: "no se pudo serializar: {error}",
    live_needs_console: "La pantalla viva necesita una consola. Usa --frame (texto) o --once (JSON) para redirigir la salida.",
    screen_error: "error en la pantalla: {error}",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_flag_accepts_en_and_es_in_any_case() {
        assert_eq!(Lang::parse("en"), Some(Lang::En));
        assert_eq!(Lang::parse("ES"), Some(Lang::Es));
        assert_eq!(Lang::parse("fr"), None);
        assert_eq!(Lang::default(), Lang::En, "English is the default");
    }

    #[test]
    fn numbers_follow_the_decimal_mark_of_the_language() {
        assert_eq!(Lang::En.decimal(12.345, 2), "12.35");
        assert_eq!(Lang::Es.decimal(12.345, 2), "12,35");
        assert_eq!(Lang::En.decimal(7.0, 0), "7");
    }

    #[test]
    fn templates_get_their_values_in_place() {
        assert_eq!(
            fill("a {x} b {y} c {x}", &[("x", "1"), ("y", "2")]),
            "a 1 b 2 c 1"
        );
    }

    #[test]
    fn every_template_keeps_its_placeholders_in_both_languages() {
        for lang in [Lang::En, Lang::Es] {
            let t = lang.texts();
            for (text, keys) in [
                (t.plan_resets_in, &["time"][..]),
                (t.api_failed_line, &["why"]),
                (t.api_ready_line, &["today", "month"]),
                (t.quiet_for, &["time"]),
                (t.api_body_ready, &["today", "month"]),
                (t.api_body_failed, &["why"]),
                (t.footer_loading, &["pct"]),
                (t.footer_keys, &["sessions", "days", "age"]),
                (t.session_in, &["folder"]),
                (t.api_err_status, &["code"]),
                (t.err_unknown_option, &["option"]),
                (t.err_needs_value, &["flag"]),
                (t.err_needs_number, &["flag"]),
                (t.err_tab_values, &["flag"]),
                (t.err_window_values, &["flag"]),
                (t.err_percent_range, &["flag"]),
                (t.calibrated, &["cost", "percent", "cap"]),
                (t.calibrate_save_failed, &["error"]),
                (t.reset_saved, &["when"]),
                (t.reset_save_failed, &["error"]),
                (t.serialize_failed, &["error"]),
                (t.screen_error, &["error"]),
            ] {
                for key in keys {
                    assert!(text.contains(&format!("{{{key}}}")), "{lang:?}: {text}");
                }
            }
        }
    }
}
