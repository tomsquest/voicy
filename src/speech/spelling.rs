//! From letters to sounds: French spelling rules, for the words the model
//! doesn't know, such as names and made-up words, and how the usual apps' names
//! are really said. And back, for the user to read what was heard.

use super::lexicon::{SYMBOLS, Sound, symbol};

/// Names said in an English way, or with fewer sounds than the model expects.
const KNOWN: &[(&str, &str)] = &[
    ("chat", "tʃat"),
    ("chrome", "kʁom"),
    ("dev", "dɛv"),
    ("discord", "diskɔʁd"),
    ("docker", "dɔkœʁ"),
    ("excel", "ɛksɛl"),
    ("firefox", "fiʁfɔks fɛʁfɔks fajœʁfɔks fajofɔks"),
    ("g", "ʒi"),
    ("gchat", "ʒetʃat ʒitʃat dʒitʃat ʒetʃɛt ʒeʃat ʒeʃɛt"),
    ("github", "gitœb"),
    ("gitlab", "gitlab"),
    ("gmail", "dʒimɛl ʒemɛl"),
    ("google", "gugœl gugl"),
    ("intel", "intɛl"),
    ("intellij", "intɛliʒi intɛlidʒ intɛlidʒe"),
    ("jira", "dʒiʁa ʒiʁa"),
    ("linkedin", "linkœdin linkdin"),
    ("notion", "noʃœn nosjɔ̃"),
    ("outlook", "awtluk"),
    ("settings", "sɛtiŋs sɛtiŋ"),
    ("slack", "slak"),
    ("spotify", "spotifaj spɔtifaj spotifi"),
    ("steam", "stim"),
    ("tchat", "tʃat tʃɛt"),
    ("teams", "tims"),
    ("terminal", "tɛʁminal taminal"),
    ("twitter", "twitœʁ"),
    ("whatsapp", "watsap"),
    ("youtube", "jutub jutyb"),
    ("zoom", "zum"),
];

/// Letters alone, and digits.
const NAMED: &str = "a:a b:be c:se d:de e:ø f:ɛf g:ʒe h:aʃ i:i j:ʒi k:ka l:ɛl m:ɛm n:ɛn o:o p:pe \
    q:ky r:ɛʁ s:ɛs t:te u:y v:ve w:dublve x:iks y:igʁɛk z:zɛd \
    0:zeʁo 1:œ̃ 2:dø 3:tʁwa 4:katʁ 5:sɛ̃k 6:sis 7:sɛt 8:ɥit 9:nœf";

/// Consonants a word may start with, but one alone.
const STARTS: &str = "bl br ch cl cr dr dj dz fl fr gh gl gn gr kh kl kn kr kw ll ph pl pn pr ps pt \
    qu rh sc sh sk sl sm sn sp sq st sv sw tc th tr ts tw vl vr wh wr";

/// Letters, what must come after them, and their sounds. The first that fits
/// counts. After them: `V` a vowel, `C` a consonant or the end, `I` a letter
/// that softens `c` and `g`, `N` what keeps `n` in a nasal vowel, `B` a `b` or
/// a `p`, `$` the end, `X` two consonants or a last one. Before them: `^` the
/// start.
const FRENCH: &[(&str, &str, &str)] = &[
    ("ouille", "", "uj"),
    ("aient", "$", "ɛ"),
    ("rent", "$", "ʁ"),
    ("eaux", "$", "o"),
    ("ouill", "V", "uj"),
    ("euill", "", "œj"),
    ("ueill", "", "œj"),
    ("aille", "", "aj"),
    ("eille", "", "ɛj"),
    ("tion", "$", "sjɔ̃"),
    ("ueil", "", "œj"),
    ("euil", "", "œj"),
    ("aill", "V", "aj"),
    ("eill", "V", "ɛj"),
    ("ouin", "N", "wɛ̃"),
    ("ille", "", "ij"),
    ("ouil", "$", "uj"),
    ("tch", "", "tʃ"),
    ("sch", "", "ʃ"),
    ("chr", "", "kʁ"),
    ("yer", "$", "je"),
    ("eau", "", "o"),
    ("oeu", "", "œ"),
    ("aux", "$", "o"),
    ("ail", "$", "aj"),
    ("eil", "$", "ɛj"),
    ("ill", "V", "ij"),
    ("oin", "N", "wɛ̃"),
    ("ain", "N", "ɛ̃"),
    ("aim", "N", "ɛ̃"),
    ("ein", "N", "ɛ̃"),
    ("ien", "N", "jɛ̃"),
    ("éen", "N", "eɛ̃"),
    ("cqu", "", "k"),
    ("ing", "$", "iŋ"),
    ("ent", "$", "ɑ̃"),
    ("ais", "$", "ɛ"),
    ("ait", "$", "ɛ"),
    ("au", "", "o"),
    ("œu", "", "œ"),
    ("oi", "", "wa"),
    ("oy", "V", "waj"),
    ("oo", "", "u"),
    ("ou", "V", "w"),
    ("ou", "", "u"),
    ("où", "", "u"),
    ("oû", "", "u"),
    ("eu", "X", "œ"),
    ("eu", "", "ø"),
    ("ai", "", "ɛ"),
    ("aî", "", "ɛ"),
    ("ay", "V", "ɛj"),
    ("ay", "", "ɛ"),
    ("ei", "", "ɛ"),
    ("ey", "$", "ɛ"),
    ("ee", "", "i"),
    ("ie", "$", "i"),
    ("ue", "$", "y"),
    ("ée", "$", "e"),
    ("in", "N", "ɛ̃"),
    ("yn", "N", "ɛ̃"),
    ("un", "N", "œ̃"),
    ("an", "N", "ɑ̃"),
    ("en", "N", "ɑ̃"),
    ("on", "N", "ɔ̃"),
    ("im", "B", "ɛ̃"),
    ("ym", "B", "ɛ̃"),
    ("um", "B", "œ̃"),
    ("am", "B", "ɑ̃"),
    ("em", "B", "ɑ̃"),
    ("om", "B", "ɔ̃"),
    ("gu", "I", "g"),
    ("ge", "V", "ʒ"),
    ("gn", "", "ɲ"),
    ("gg", "", "g"),
    ("gh", "", "g"),
    ("ch", "", "ʃ"),
    ("ck", "", "k"),
    ("cc", "I", "ks"),
    ("cc", "", "k"),
    ("qu", "", "k"),
    ("ph", "", "f"),
    ("th", "", "t"),
    ("sh", "", "ʃ"),
    ("sc", "I", "s"),
    ("ss", "", "s"),
    ("er", "$", "e"),
    ("ez", "$", "e"),
    ("es", "$", ""),
    ("ll", "", "l"),
    ("tt", "", "t"),
    ("pp", "", "p"),
    ("nn", "", "n"),
    ("mm", "", "m"),
    ("rr", "", "ʁ"),
    ("ff", "", "f"),
    ("dd", "", "d"),
    ("bb", "", "b"),
    ("zz", "", "z"),
    ("a", "", "a"),
    ("à", "", "a"),
    ("â", "", "a"),
    ("b", "", "b"),
    ("c", "I", "s"),
    ("c", "", "k"),
    ("ç", "", "s"),
    ("d", "", "d"),
    ("e", "$", ""),
    ("e", "X", "ɛ"),
    ("e", "^", "e"),
    ("e", "", "ə"),
    ("é", "", "e"),
    ("è", "", "ɛ"),
    ("ê", "", "ɛ"),
    ("ë", "", "ɛ"),
    ("f", "", "f"),
    ("g", "I", "ʒ"),
    ("g", "", "g"),
    ("h", "", ""),
    ("i", "V", "j"),
    ("i", "", "i"),
    ("î", "", "i"),
    ("ï", "", "i"),
    ("j", "", "ʒ"),
    ("k", "", "k"),
    ("l", "", "l"),
    ("m", "", "m"),
    ("n", "", "n"),
    ("o", "X", "ɔ"),
    ("o", "", "o"),
    ("ô", "", "o"),
    ("ö", "", "ø"),
    ("œ", "", "œ"),
    ("p", "", "p"),
    ("q", "", "k"),
    ("r", "", "ʁ"),
    ("s", "", "s"),
    ("t", "", "t"),
    ("u", "V", "ɥ"),
    ("u", "", "y"),
    ("ù", "", "y"),
    ("û", "", "y"),
    ("ü", "", "y"),
    ("v", "", "v"),
    ("w", "", "w"),
    ("x", "", "ks"),
    ("y", "V", "j"),
    ("y", "", "i"),
    ("z", "", "z"),
];

/// What an English speaker reads otherwise: tried first, for a second way.
const ENGLISH: &[(&str, &str, &str)] = &[
    ("oogle", "$", "ugœl"),
    ("tch", "", "tʃ"),
    ("ch", "", "tʃ"),
    ("ea", "", "i"),
    ("ew", "", "ju"),
    ("ow", "", "o"),
    ("ay", "", "ɛj"),
    ("er", "$", "œʁ"),
    ("in", "", "in"),
    ("im", "", "im"),
    ("an", "", "an"),
    ("am", "", "am"),
    ("en", "", "ɛn"),
    ("em", "", "ɛm"),
    ("on", "", "ɔn"),
    ("un", "", "œn"),
    ("um", "", "œm"),
    ("g", "", "g"),
    ("j", "", "dʒ"),
    ("u", "X", "œ"),
    ("u", "", "u"),
];

fn vowel(letter: char) -> bool {
    "aàâeéèêëiîïoôöœuùûüy".contains(letter)
}

/// The sounds written in IPA. None if one isn't French.
fn sounds(ipa: &str) -> Option<Vec<Sound>> {
    let mut sounds = vec![];
    let mut rest = ipa;
    while !rest.is_empty() {
        // Sounds the model has under another symbol.
        let same = [
            ("ɲ", "ɔ̃"),
            ("r", "ʁ"),
            ("ɡ", "g"),
            ("ʀ", "ʁ"),
            ("ɑ", "a"),
            ("h", ""),
            ("ː", ""),
        ];
        // The nasal vowels first: an "ɔ̃" starts with an "ɔ".
        let found = (0_u8..)
            .zip(SYMBOLS)
            .filter(|(_, symbol)| rest.starts_with(symbol))
            .max_by_key(|(_, symbol)| symbol.len());
        if let Some((sound, symbol)) = found {
            sounds.push(sound);
            rest = &rest[symbol.len()..];
        } else {
            let (symbol, same) = same.iter().find(|(symbol, _)| rest.starts_with(symbol))?;
            sounds.extend(
                (0_u8..)
                    .zip(SYMBOLS)
                    .find(|(_, s)| s == same)
                    .map(|(s, _)| s),
            );
            rest = &rest[symbol.len()..];
        }
    }
    (!sounds.is_empty()).then_some(sounds)
}

/// The ways to say `word`, which the model says in these `ways`, if it knows
/// it. None at all if it can't be read.
pub fn ways(word: &str, ways: Option<&Vec<Vec<Sound>>>) -> Vec<Vec<Sound>> {
    if let Some(ipa) = spelled_out(word) {
        return sounds(ipa).into_iter().collect();
    }
    let known = KNOWN.iter().find(|(known, _)| *known == word);
    let known = known.map_or("", |(_, ipa)| ipa).split_whitespace();
    let mut all: Vec<_> = ways.cloned().unwrap_or_default();
    all.extend(known.filter_map(sounds));
    if all.is_empty() {
        all = read(word);
    }
    // French often drops its "e": "f'nêtre".
    let shorter: Vec<_> = all.iter().filter_map(|way| without_schwa(way)).collect();
    all.extend(shorter);
    let mut unique: Vec<Vec<Sound>> = vec![];
    for way in all {
        if !unique.contains(&way) {
            unique.push(way);
        }
    }
    unique
}

/// Whether voicy knows how it is said, the model or not.
pub fn is_sure(word: &str) -> bool {
    spelled_out(word).is_some_and(|ipa| sounds(ipa).is_some())
        || KNOWN.iter().any(|(known, _)| *known == word)
}

/// The sounds between the slashes of `/bugi/`.
fn spelled_out(word: &str) -> Option<&str> {
    word.strip_prefix('/')?.strip_suffix('/')
}

fn without_schwa(way: &[Sound]) -> Option<Vec<Sound>> {
    let shorter: Vec<Sound> = (way.iter().copied())
        .filter(|&sound| symbol(sound) != "ə")
        .collect();
    let speakable =
        (shorter.iter().map(|&sound| symbol(sound))).any(|sound| is_oral(sound) || is_nasal(sound));
    (speakable && shorter.len() < way.len()).then_some(shorter)
}

/// How a word may be read. Its digits are said apart from its letters:
/// "office365".
fn read(word: &str) -> Vec<Vec<Sound>> {
    let letters: Vec<char> = word.chars().filter(|c| !"-'’.".contains(*c)).collect();
    let parts: Vec<_> = (letters.chunk_by(|a, b| a.is_numeric() == b.is_numeric()))
        .map(read_part)
        .collect();
    let most = parts.iter().map(Vec::len).max().unwrap_or(0);
    // The next way of each part, or its last one. None if one can't be read.
    (0..most)
        .filter_map(|i| {
            let ways = parts.iter().map(|ways| ways.get(i).or(ways.last()));
            Some(
                ways.collect::<Option<Vec<_>>>()?
                    .into_iter()
                    .flatten()
                    .copied()
                    .collect(),
            )
        })
        .collect()
}

/// In French, with its last consonants or not, then in an English way.
fn read_part(letters: &[char]) -> Vec<Vec<Sound>> {
    let name_of = |letter: char| {
        (NAMED.split_whitespace())
            .find_map(|named| named.strip_prefix(letter)?.strip_prefix(':'))
            .map(str::to_owned)
    };
    let pronounceable =
        letters.iter().any(|&c| vowel(c)) && letters.iter().all(|c| !c.is_numeric());
    if !pronounceable || letters.len() == 1 {
        let names: Option<String> = letters.iter().map(|&letter| name_of(letter)).collect();
        return names.and_then(|names| sounds(&names)).into_iter().collect();
    }
    // "gchat" starts with a letter's name.
    let start: String = letters.iter().take(2).collect();
    let apart = !start.chars().any(vowel)
        && letters[0] != letters[1]
        && !STARTS.split_whitespace().any(|known| known == start);
    let (name, letters) = if apart {
        (name_of(letters[0]).unwrap_or_default(), &letters[1..])
    } else {
        (String::new(), letters)
    };
    [(false, false), (false, true), (true, true)]
        .into_iter()
        .filter_map(|(english, whole)| {
            sounds(&format!("{name}{}", by_rules(letters, english, whole)?))
        })
        .collect()
}

/// `whole`: with its last consonants, that French leaves silent.
fn by_rules(letters: &[char], english: bool, whole: bool) -> Option<String> {
    // The mark of the plural.
    let letters = match letters {
        [one @ .., 's'] if !whole && one.len() > 2 && !one.ends_with(&['s']) => one,
        all => all,
    };
    let mut end = letters.len();
    if !whole {
        while end > 2
            && "tdsxzp".contains(letters[end - 1])
            && letters[..end - 1].iter().any(|&c| vowel(c))
        {
            end -= 1;
        }
    }
    let silent = end < letters.len();
    let mut sounds = String::new();
    let mut at = 0;
    while at < end {
        let rest: String = letters[at..].iter().collect();
        let after = |letters_taken: usize, what: &str| {
            let next = |i: usize| letters.get(at + letters_taken + i).copied();
            let consonant = |c: char| !vowel(c);
            match what {
                "^" => at == 0,
                "$" => at + letters_taken == letters.len(),
                "V" => next(0).is_some_and(vowel),
                "I" => next(0).is_some_and(|c| "eéèêëiîïy".contains(c)),
                "N" => next(0).is_none_or(|c| !vowel(c) && !"nmh".contains(c)),
                "B" => next(0).is_some_and(|c| "bp".contains(c)),
                "X" => {
                    next(0).is_some_and(consonant)
                        && next(1).is_none_or(|c| {
                            Some(c) == next(0) || consonant(c) && !"rlh".contains(c)
                        })
                }
                _ => true,
            }
        };
        let rules = (if english { ENGLISH } else { &[] }).iter().chain(FRENCH);
        // An "es" that is said, as in "kubernetes".
        let rules = rules.filter(|(spelled, _, _)| !whole || *spelled != "es");
        let (taken, said) = rules
            .filter(|(spelled, _, _)| rest.starts_with(spelled))
            .map(|(spelled, next, said)| (spelled.chars().count(), next, *said))
            .find(|(taken, next, _)| after(*taken, next))
            .map(|(taken, _, said)| (taken, said))?;
        let between_vowels =
            at > 0 && vowel(letters[at - 1]) && letters.get(at + 1).is_some_and(|&c| vowel(c));
        sounds.push_str(if letters[at] == 's' && taken == 1 && between_vowels {
            "z"
        } else {
            said
        });
        at += taken;
    }
    // The silent consonant had its effect on the vowel before it: "et", "ot".
    if silent && sounds.ends_with('ɔ') {
        sounds.pop();
        sounds.push('o');
    }
    Some(sounds)
}

/// What was said between `before` and `after` in `heard`, where they may have
/// been heard a little otherwise.
pub fn between<'a>(before: &[Sound], heard: &'a [Sound], after: &[Sound]) -> &'a [Sound] {
    /// The end of the start of `heard` most like `sounds`.
    fn end_of(sounds: &[Sound], heard: &[Sound]) -> usize {
        let mut changes: Vec<usize> = (0..=heard.len()).collect();
        for (i, sound) in sounds.iter().enumerate() {
            let mut diagonal = changes[0];
            changes[0] = i + 1;
            for (j, other) in heard.iter().enumerate() {
                let other = diagonal + usize::from(sound != other);
                diagonal = changes[j + 1];
                changes[j + 1] = other.min(diagonal + 1).min(changes[j] + 1);
            }
        }
        let ends = changes.iter().enumerate();
        ends.min_by_key(|(_, changes)| **changes)
            .map_or(0, |(end, _)| end)
    }
    let rest = &heard[end_of(before, heard)..];
    let reversed = |sounds: &[Sound]| sounds.iter().rev().copied().collect::<Vec<_>>();
    &rest[..rest.len() - end_of(&reversed(after), &reversed(rest))]
}

/// The sounds as IPA.
pub fn ipa(way: &[Sound]) -> String {
    way.iter().map(|&sound| symbol(sound)).collect()
}

/// The sounds of a word in French letters: "goklode". Read again, they nearly always
/// give the same sounds, or ones hard to tell from them.
pub fn letters(way: &[Sound]) -> String {
    let mut text = String::new();
    let mut rest = way;
    let mut before = "";
    while let [first, others @ ..] = rest {
        let sound = symbol(*first);
        let next = |i: usize| others.get(i).map_or("", |&sound| symbol(sound));
        let (next, after) = (next(0), next(1));
        let (written, taken) = match (sound, next) {
            ("w", "a") if !is_open(after) => ("oi", 2),
            ("j", "ɛ̃") if !is_oral(before) && !is_open(after) => ("ien", 2),
            _ => (in_place(before, sound, next, after), 1),
        };
        if is_nasal(before) && (is_open(sound) || matches!(sound, "n" | "m")) {
            text.push('-');
        } else if sound != "j"
            // Together, they would be another vowel.
            && matches!(
                (text.chars().last(), written.chars().next()),
                (Some('a'), Some('i' | 'u')) | (Some('o'), Some('i' | 'u' | 'o' | 'e'))
            )
        {
            text.push('h');
        }
        text.push_str(written);
        before = symbol(rest[taken - 1]);
        rest = &rest[taken..];
    }
    // Silent without it.
    if matches!(before, "n" | "t" | "d" | "p" | "s" | "z" | "g") {
        text.push('e');
    }
    text
}

/// The letters of `sound` between these others, "" for none.
fn in_place(before: &str, sound: &'static str, next: &str, after: &str) -> &'static str {
    let last = next.is_empty();
    // With an "n" or an "m", they may be read as a nasal vowel.
    let may_be_nasal = matches!(before, "a" | "i" | "o" | "ɔ" | "y");
    match sound {
        "j" if matches!(before, "o" | "ɔ" | "y") => "ï",
        "j" if before == "i" && is_open(next) => "ll",
        "j" if before == "i" => "lle",
        "j" if is_oral(before) && is_open(next) => "ill",
        "j" if is_oral(before) => "ille",
        "e" | "ɛ" if next == "j" => "e",
        "i" if is_oral(before) => "ï",
        "ə" if !before.is_empty() && !is_open(next) && next != "s" && is_open(after) => "e",
        "n" if may_be_nasal && !last && !is_open(next) => "nn",
        "m" if may_be_nasal && matches!(next, "b" | "p") => "mm",
        // Between vowels, an "s" is a "z".
        "s" if is_oral(before) && (last || is_open(next)) => "ss",
        "g" if last || matches!(next, "i" | "e" | "ɛ" | "ə" | "ø" | "œ" | "ɛ̃" | "j") => "gu",
        "u" | "w" => "ou",
        "ø" | "œ" | "ə" => "eu",
        "y" | "ɥ" => "u",
        "ɔ" => "o",
        "ɛ" => "è",
        "e" => "é",
        "ɔ̃" => "on",
        "ɑ̃" => "an",
        "ɛ̃" => "in",
        "œ̃" => "un",
        "j" => "y",
        "ʒ" => "j",
        "ʃ" => "ch",
        "ŋ" => "ng",
        "ʁ" => "r",
        "x" => "kh",
        same => same,
    }
}

fn is_nasal(sound: &str) -> bool {
    sound.ends_with('\u{303}')
}

fn is_oral(sound: &str) -> bool {
    matches!(
        sound,
        "u" | "i" | "ø" | "ɔ" | "a" | "œ" | "ə" | "ɛ" | "y" | "e" | "o"
    )
}

/// Whether its letters start with a vowel.
fn is_open(sound: &str) -> bool {
    is_oral(sound) || is_nasal(sound) || matches!(sound, "j" | "w" | "ɥ")
}

#[cfg(test)]
mod tests {
    use super::super::lexicon::is_slight;
    use super::*;

    fn said(word: &str) -> Vec<String> {
        ways(word, None).iter().map(|way| ipa(way)).collect()
    }

    #[test]
    fn made_up_words_are_read_as_french_or_english() {
        for (word, way) in [
            ("boogie", "bugi"),
            ("boulga", "bulga"),
            ("gchat", "ʒetʃat"),
            ("murmure", "myʁmyʁ"),
            ("chaussette", "ʃosɛt"),
            ("bidule", "bidyl"),
            ("zigouigoui", "zigwigwi"),
            ("kubernetes", "kybɛʁnətɛs"),
            ("vpn", "vepeɛn"),
            ("firefox", "fiʁfɔks"),
            ("plex", "plɛks"),
            ("office365", "ɔfistʁwasissɛ̃k"),
            ("mp3", "ɛmpetʁwa"),
        ] {
            assert!(
                said(word).iter().any(|w| w == way),
                "{word}: {:?}",
                said(word)
            );
        }
    }

    #[test]
    fn a_word_may_be_written_as_it_sounds() {
        assert_eq!(said("/ʒitʃat/"), ["ʒitʃat"]);
        assert!(is_sure("/ʒitʃat/") && !is_sure("/ab€/"));
        assert_eq!(said("/ɔ̃sɛ̃/"), ["ɔ̃sɛ̃"]);
        assert_eq!(said("/ʒi%/"), [""; 0]);
        assert_eq!(said("日本"), [""; 0]);
    }

    #[test]
    fn new_words_are_found_between_others_not_heard_well() {
        let way = |ipa| sounds(ipa).unwrap();
        let new = |before, heard, after: &[Sound]| ipa(between(&way(before), &way(heard), after));
        assert_eq!(new("kit", "kitʒitʃat", &[]), "ʒitʃat");
        assert_eq!(new("go", "loʒitʃat", &[]), "ʒitʃat");
        assert_eq!(new("kit", "kitbugimɛ̃tnɑ̃", &way("mɛ̃tənɑ̃")), "bugi");
    }

    #[test]
    fn sounds_are_written_in_letters_that_read_the_same() {
        for (ipa_heard, expected) in [
            ("gotaminal", "gotaminal"),
            ("goklɔd", "goklode"),
            ("nɔ̃setɛ̃", "nonsétin"),
            ("nulin", "nouline"),
            ("klo", "klo"),
            ("ʒitʃat", "jitchate"),
            ("ʃɑ̃te", "chanté"),
            ("ʒəmɛ", "jemè"),
            ("dø", "deu"),
            ("vwa", "voi"),
            ("ʒwɛ̃", "jouin"),
            ("bjɛ̃", "bien"),
            ("sɥi", "sui"),
            ("intɛl", "inntèl"),
            ("simpl", "simmpl"),
            ("mami", "mami"),
            ("gide", "guidé"),
            ("bag", "bague"),
            ("pase", "passé"),
            ("fas", "fasse"),
            ("tasjɔ̃", "tassyon"),
            ("poze", "pozé"),
            ("maiz", "maïze"),
            ("kaut", "kaoute"),
            ("kayt", "kahute"),
            ("koɔpeʁe", "kohopéré"),
            ("fij", "fille"),
            ("fije", "fillé"),
            ("abɛj", "abeille"),
            ("tʁavaje", "travaillé"),
            ("paʁkiŋ", "parking"),
            ("zigzag", "zigzague"),
        ] {
            let heard = sounds(ipa_heard).unwrap();
            let written = letters(&heard);
            assert_eq!(written, expected, "{ipa_heard}");
            let alike = |(&a, &b): (&Sound, &Sound)| a == b || is_slight((Some(a), Some(b)));
            let same =
                |way: &Vec<Sound>| way.len() == heard.len() && way.iter().zip(&heard).all(alike);
            assert!(
                ways(&written, None).iter().any(same),
                "{ipa_heard}: {:?}",
                said(&written)
            );
        }
    }

    #[test]
    fn some_sounds_are_told_but_cant_be_read_again() {
        for (heard, expected) in [
            ("kɔ̃mi", "kon-mi"),
            ("ʃɑ̃kɔ̃i", "chankon-i"),
            ("kobɔj", "koboï"),
            ("ʒve", "jvé"),
        ] {
            assert_eq!(letters(&sounds(heard).unwrap()), expected);
        }
    }

    #[test]
    fn a_schwa_may_be_dropped_but_not_the_only_vowel() {
        let way = |ipa| sounds(ipa).unwrap();
        let ways = |ipa| ways("mot", Some(&vec![way(ipa)]));
        assert_eq!(ways("fənɛtʁ"), [way("fənɛtʁ"), way("fnɛtʁ")]);
        assert_eq!(ways("lə"), [way("lə")]);
    }
}
