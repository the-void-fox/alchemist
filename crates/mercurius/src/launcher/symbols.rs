//! Знаки: `:` и слово — алхимия (весь блок U+1F700, по-русски и
//! по-английски), планеты, стрелки, типографика, математика, валюты, а с
//! фичей `launcher-emoji` и `emoji = true` — эмодзи (`super::emoji`).
//! Enter копирует знак.

use super::{
    Provider,
    item::{Action, Icon, Item, score},
};

/// Знак и слова, по которым он находится.
const SYMBOLS: &[(&str, &str)] = &[
    ("🜀", "квинтэссенция эфир quintessence"),
    ("🜁", "воздух стихия air"),
    ("🜂", "огонь стихия fire"),
    ("🜃", "земля стихия earth"),
    ("🜄", "вода стихия water"),
    ("🜅", "царская водка азотная кислота aquafortis"),
    ("🜆", "царская водка aqua regia"),
    ("🜇", "царская водка aqua regia-2"),
    ("🜈", "живая вода спирт aqua vitae"),
    ("🜉", "живая вода спирт aqua vitae-2"),
    ("🜊", "уксус vinegar"),
    ("🜋", "уксус vinegar-2"),
    ("🜌", "уксус vinegar-3"),
    ("🜍", "сера sulfur"),
    ("🜎", "философская сера philosophers sulfur"),
    ("🜏", "чёрная сера black sulfur"),
    ("🜐", "сулема mercury sublimate"),
    ("🜑", "сулема mercury sublimate-2"),
    ("🜒", "сулема mercury sublimate-3"),
    ("🜓", "киноварь cinnabar"),
    ("🜔", "соль salt"),
    ("🜕", "селитра nitre"),
    ("🜖", "купорос vitriol"),
    ("🜗", "купорос vitriol-2"),
    ("🜘", "каменная соль rock salt"),
    ("🜙", "каменная соль rock salt-2"),
    ("🜚", "золото gold"),
    ("🜛", "серебро silver"),
    ("🜜", "железная руда iron ore"),
    ("🜝", "железная руда iron ore-2"),
    ("🜞", "crocus of iron"),
    ("🜟", "regulus of iron"),
    ("🜠", "медная руда copper ore"),
    ("🜡", "iron-copper ore"),
    ("🜢", "sublimate of copper"),
    ("🜣", "crocus of copper"),
    ("🜤", "crocus of copper-2"),
    ("🜥", "copper antimoniate"),
    ("🜦", "salt of copper antimoniate"),
    ("🜧", "sublimate of salt of copper"),
    ("🜨", "ярь-медянка verdigris"),
    ("🜩", "оловянная руда tin ore"),
    ("🜪", "свинцовая руда lead ore"),
    ("🜫", "сурьмяная руда antimony ore"),
    ("🜬", "sublimate of antimony"),
    ("🜭", "salt of antimony"),
    ("🜮", "sublimate of salt of antimony"),
    ("🜯", "vinegar of antimony"),
    ("🜰", "regulus of antimony"),
    ("🜱", "regulus of antimony-2"),
    ("🜲", "королёк regulus"),
    ("🜳", "королёк regulus-2"),
    ("🜴", "королёк regulus-3"),
    ("🜵", "королёк regulus-4"),
    ("🜶", "щёлочь alkali"),
    ("🜷", "щёлочь alkali-2"),
    ("🜸", "марказит marcasite"),
    ("🜹", "нашатырь sal-ammoniac"),
    ("🜺", "мышьяк arsenic"),
    ("🜻", "реальгар realgar"),
    ("🜼", "реальгар realgar-2"),
    ("🜽", "аурипигмент auripigment"),
    ("🜾", "висмут bismuth ore"),
    ("🜿", "винный камень tartar"),
    ("🝀", "винный камень tartar-2"),
    ("🝁", "негашёная известь quick lime"),
    ("🝂", "бура borax"),
    ("🝃", "бура borax-2"),
    ("🝄", "бура borax-3"),
    ("🝅", "квасцы alum"),
    ("🝆", "масло oil"),
    ("🝇", "дух спирт spirit"),
    ("🝈", "тинктура настойка tincture"),
    ("🝉", "камедь gum"),
    ("🝊", "воск wax"),
    ("🝋", "порошок powder"),
    ("🝌", "окалина calx"),
    ("🝍", "тутия tutty"),
    ("🝎", "мёртвая голова caput mortuum"),
    ("🝏", "скипетр юпитера scepter of jove"),
    ("🝐", "кадуцей caduceus"),
    ("🝑", "трезубец trident"),
    ("🝒", "трезубец со звездой starred trident"),
    ("🝓", "магнит магнитный железняк lodestone"),
    ("🝔", "мыло soap"),
    ("🝕", "моча urine"),
    ("🝖", "навоз horse dung"),
    ("🝗", "пепел зола ashes"),
    ("🝘", "поташ pot ashes"),
    ("🝙", "кирпич brick"),
    ("🝚", "толчёный кирпич powdered brick"),
    ("🝛", "амальгама amalgam"),
    ("🝜", "слой на слой stratum super stratum"),
    ("🝝", "слой на слой stratum super stratum-2"),
    ("🝞", "возгонка sublimation"),
    ("🝟", "осадок precipitate"),
    ("🝠", "перегонка дистилляция distill"),
    ("🝡", "растворение dissolve"),
    ("🝢", "растворение dissolve-2"),
    ("🝣", "очищение purify"),
    ("🝤", "гниение putrefaction"),
    ("🝥", "тигель crucible"),
    ("🝦", "тигель crucible-2"),
    ("🝧", "тигель crucible-3"),
    ("🝨", "тигель crucible-4"),
    ("🝩", "тигель crucible-5"),
    ("🝪", "перегонный куб аламбик alembic"),
    ("🝫", "водяная баня bath of mary"),
    ("🝬", "паровая баня bath of vapours"),
    ("🝭", "реторта retort"),
    ("🝮", "час hour"),
    ("🝯", "ночь night"),
    ("🝰", "сутки day-night"),
    ("🝱", "месяц month"),
    ("🝲", "полдрахмы half dram"),
    ("🝳", "пол-унции half ounce"),
    ("☿", "ртуть меркурий mercury"),
    ("☉", "солнце золото sun gold"),
    ("☽", "луна серебро moon silver"),
    ("♀", "венера медь venus copper"),
    ("♂", "марс железо mars iron"),
    ("♃", "юпитер олово jupiter tin"),
    ("♄", "сатурн свинец saturn lead"),
    ("♁", "сурьма земля antimony earth"),
    ("⊕", "земля earth"),
    ("☊", "восходящий узел ascending node"),
    ("☋", "нисходящий узел descending node"),
    ("☌", "соединение conjunction"),
    ("☍", "оппозиция opposition"),
    ("→", "стрелка вправо arrow right"),
    ("←", "стрелка влево arrow left"),
    ("↑", "стрелка вверх arrow up"),
    ("↓", "стрелка вниз arrow down"),
    ("↔", "стрелка arrow both"),
    ("⇒", "следует implies"),
    ("—", "тире em dash"),
    ("–", "короткое тире en dash"),
    ("«", "кавычка ёлочка открывающая guillemet"),
    ("»", "кавычка ёлочка закрывающая guillemet"),
    ("„", "кавычка лапка открывающая quote"),
    ("“", "кавычка лапка закрывающая quote"),
    ("…", "многоточие ellipsis"),
    ("·", "точка по центру middle dot"),
    ("•", "маркер bullet"),
    ("№", "номер numero"),
    ("§", "параграф section"),
    ("¶", "абзац pilcrow"),
    ("±", "плюс-минус plus minus"),
    ("×", "умножить times"),
    ("÷", "разделить divide"),
    ("≈", "примерно approx"),
    ("≠", "не равно not equal"),
    ("≤", "меньше или равно less equal"),
    ("≥", "больше или равно greater equal"),
    ("∞", "бесконечность infinity"),
    ("√", "корень root"),
    ("∑", "сумма sum"),
    ("∏", "произведение product"),
    ("∫", "интеграл integral"),
    ("∂", "частная производная partial"),
    ("∆", "дельта delta"),
    ("π", "пи pi"),
    ("°", "градус degree"),
    ("‰", "промилле per mille"),
    ("€", "евро euro"),
    ("£", "фунт pound"),
    ("¥", "иена yen"),
    ("₽", "рубль ruble"),
    ("₴", "гривна hryvnia"),
    ("zł", "злотый zloty"),
    ("₿", "биткоин bitcoin"),
    ("✓", "галочка check"),
    ("✗", "крестик cross"),
    ("★", "звезда star"),
    ("☆", "звезда контур star outline"),
    ("♥", "сердце heart"),
    ("™", "товарный знак trademark"),
    ("©", "копирайт copyright"),
    ("®", "зарегистрировано registered"),
    ("⌘", "command"),
    ("⌥", "option alt"),
    ("⇧", "shift"),
    ("⌫", "backspace"),
    ("⏎", "enter return"),
    ("␣", "пробел space"),
];

pub struct Symbols {
    prefix: String,
    /// Искать и среди эмодзи.
    emoji: bool,
}

impl Symbols {
    pub fn new(prefix: &str, emoji: bool) -> Self {
        Self {
            prefix: prefix.into(),
            emoji,
        }
    }

    /// Эмодзи, если собраны и включены.
    fn emoji(&self) -> &'static [(&'static str, &'static str)] {
        #[cfg(feature = "launcher-emoji")]
        if self.emoji {
            return super::emoji::EMOJI;
        }
        &[]
    }
}

/// Русское название эмодзи — в заголовок, английское — под него:
/// «сердце оранжевое orange heart».
fn split_names(words: &str) -> (&str, &str) {
    match words.find(|c: char| c.is_ascii_alphabetic()) {
        Some(0) | None => words.split_once(' ').unwrap_or((words, "")),
        Some(at) => (words[..at].trim_end(), &words[at..]),
    }
}

/// Каждое слово запроса — начало или кусок какого-то слова описания
/// («красное серд» — «сердце любовь красное»), в любом порядке. 0 — хоть
/// одно не нашлось; россыпь букв не в счёт.
pub fn by_words(query: &str, words: &str) -> f64 {
    let mut total = 0.0;
    let mut n = 0.0;
    for q in query.split_whitespace() {
        let best = words.split(' ').map(|w| score(q, w)).fold(0.0, f64::max);
        if best < 0.6 {
            return 0.0;
        }
        total += best;
        n += 1.0;
    }
    if n == 0.0 { 0.0 } else { total / n }
}

impl Provider for Symbols {
    fn name(&self) -> &'static str {
        "symbols"
    }

    fn prefix(&self) -> Option<&str> {
        Some(&self.prefix)
    }

    fn query(&mut self, query: &str, exclusive: bool, out: &mut Vec<Item>) {
        if !exclusive {
            return;
        }
        let query = query.trim();
        for (i, (glyph, words)) in SYMBOLS.iter().enumerate() {
            let s = if query.is_empty() {
                // Без слова — по порядку: сначала стихии и металлы.
                1.0 - i as f64 / 1000.0
            } else {
                by_words(query, words)
            };
            if s <= 0.0 {
                continue;
            }
            let title = words.split(' ').next().unwrap_or(words);
            out.push(
                Item::new(title, "знак", Action::Copy((*glyph).into()))
                    .subtitle(*words)
                    .icon(Icon::Glyph((*glyph).into()))
                    .score(s),
            );
        }
        // Эмодзи — после знаков: при равном счёте алхимия выше.
        let start = SYMBOLS.len();
        for (i, (emoji, words)) in self.emoji().iter().enumerate() {
            let s = if query.is_empty() {
                1.0 - (start + i) as f64 / 1000.0
            } else {
                by_words(query, words) * 0.99
            };
            if s <= 0.0 {
                continue;
            }
            let (title, rest) = split_names(words);
            out.push(
                Item::new(title, "эмодзи", Action::Copy((*emoji).into()))
                    .subtitle(rest)
                    .icon(Icon::Glyph((*emoji).into()))
                    .score(s),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_by_russian_and_english() {
        let mut out = Vec::new();
        Symbols::new(":", false).query("огонь", true, &mut out);
        assert_eq!(out[0].action, Action::Copy("🜂".into()));
        out.clear();
        Symbols::new(":", false).query("mercury", true, &mut out);
        out.sort_by(|a, b| b.score.total_cmp(&a.score));
        assert!(out.iter().any(|i| i.action == Action::Copy("☿".into())));
    }

    fn found(query: &str) -> Vec<String> {
        let mut out = Vec::new();
        Symbols::new(":", true).query(query, true, &mut out);
        out.sort_by(|a, b| b.score.total_cmp(&a.score));
        out.into_iter()
            .map(|i| match i.action {
                Action::Copy(s) => s,
                _ => String::new(),
            })
            .collect()
    }

    #[test]
    fn russian_title_english_below() {
        assert_eq!(
            split_names("сердце оранжевое orange heart"),
            ("сердце оранжевое", "orange heart")
        );
        assert_eq!(split_names("ок ok button"), ("ок", "ok button"));
        assert_eq!(split_names("command"), ("command", ""));
    }

    #[test]
    fn words_in_any_order() {
        assert!(by_words("красное серд", "сердце любовь красное heart") > 0.6);
        assert_eq!(by_words("синее серд", "сердце любовь красное heart"), 0.0);
        assert_eq!(by_words("", "сердце"), 0.0);
    }

    #[cfg(feature = "launcher-emoji")]
    #[test]
    fn emoji_by_russian_and_english() {
        assert_eq!(found("кот")[0], "🐱");
        assert_eq!(found("cat")[0], "🐱");
        assert!(found("сердце красное").starts_with(&["❤️".to_string()]));
        // Ё и Е — одно и то же, в обе стороны.
        assert!(found("елка").contains(&"🎄".to_string()));
        assert!(found("ёж").contains(&"🦔".to_string()));
        assert!(found("еж").contains(&"🦔".to_string()));
        // Огонь — сначала знак стихии, потом эмодзи.
        let fire = found("огонь");
        assert_eq!(fire[0], "🜂");
        assert!(fire.contains(&"🔥".to_string()));
        // Выключены — только знаки.
        let mut out = Vec::new();
        Symbols::new(":", false).query("кот", true, &mut out);
        assert!(out.iter().all(|i| i.tag != "эмодзи"));
    }
}
