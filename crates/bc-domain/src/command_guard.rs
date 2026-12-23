//! What a shell command writes in commits and pull requests. It reads just
//! enough shell to tell the arguments from the rest: a path that has our name,
//! for example, is not something that the user's repositories get.

use std::collections::HashMap;
use std::mem;

/// Parentheses and scripts one inside another that are followed.
const DEPTH_MAX: usize = 32;
/// Variables are not replaced in longer words: they can grow without an end.
const WORD_MAX: usize = 1 << 20;

/// The texts that a command gives to `git commit` and to `gh pr create|edit`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Texts {
    /// Also the titles, the trailers and the bodies.
    pub messages: Vec<String>,
    /// Of the pull requests.
    pub branches: Vec<String>,
    /// The ones that have more messages: relative to the directory of the
    /// command, or as they are if they start with `/` or `~`.
    pub files: Vec<String>,
}

pub fn texts(command: &str) -> Texts {
    let mut shell = Shell::default();
    shell.script(command);
    shell.found
}

/// What a word or the output of a command amounts to.
#[derive(Clone, Debug, Default)]
struct Word {
    text: String,
    /// The ones whose text is also in it.
    files: Vec<String>,
    /// It is the name of a file with this text, instead of the text: `<(…)`.
    is_file: bool,
}

impl Word {
    /// Its value if it is an option with it, like `--title=x`.
    fn value(&self, text: &str) -> Self {
        Self { text: text.to_owned(), ..self.clone() }
    }

    fn append(&mut self, other: Self) {
        self.text.push_str(&other.text);
        self.files.extend(other.files);
    }
}

#[derive(Debug, Default)]
struct Command {
    words: Vec<Word>,
    input: Option<Word>,
    /// Its input is the output of the one before.
    piped: bool,
    directory: String,
}

struct Heredoc {
    command: usize,
    end: String,
    strip_tabs: bool,
    literal: bool,
}

/// Reads a script. The words come out expanded as far as it is known.
#[derive(Default)]
struct Shell {
    text: Vec<char>,
    at: usize,
    depth: usize,
    directory: String,
    variables: HashMap<String, Word>,
    found: Texts,
}

impl Shell {
    /// Reads another script, in the middle of this one.
    fn script(&mut self, text: &str) -> Option<Word> {
        self.nested(text, |shell| shell.list(None))
    }

    fn nested<T: Default>(&mut self, text: &str, read: impl FnOnce(&mut Self) -> T) -> T {
        if self.depth == DEPTH_MAX {
            return T::default();
        }
        let outer = (mem::replace(&mut self.text, text.chars().collect()), mem::take(&mut self.at));
        self.depth += 1;
        let read = read(self);
        self.depth -= 1;
        (self.text, self.at) = outer;
        read
    }

    fn peek(&self, ahead: usize) -> Option<char> {
        self.text.get(self.at + ahead).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek(0);
        self.at += usize::from(c.is_some());
        c
    }

    /// Goes over the next character if it is this one.
    fn eat(&mut self, c: char) -> bool {
        let found = self.peek(0) == Some(c);
        self.at += usize::from(found);
        found
    }

    /// Commands until the end, or until what closes them. Their output, if it
    /// is known.
    fn list(&mut self, close: Option<char>) -> Option<Word> {
        let mut commands: Vec<Command> = vec![];
        let mut command = Command::default();
        let mut heredocs: Vec<Heredoc> = vec![];
        while let Some(c) = self.peek(0) {
            if Some(c) == close {
                self.at += 1;
                break;
            }
            match c {
                ' ' | '\t' | '\r' => self.at += 1,
                '\\' if self.peek(1) == Some('\n') => self.at += 2,
                '#' => {
                    while self.peek(0).is_some_and(|c| c != '\n') {
                        self.at += 1;
                    }
                }
                '\n' => {
                    self.at += 1;
                    self.end(&mut commands, &mut command);
                    for heredoc in heredocs.drain(..) {
                        let body = self.heredoc(&heredoc);
                        if let Some(command) = commands.get_mut(heredoc.command) {
                            command.input = Some(body);
                        }
                    }
                }
                '&' if self.peek(1) == Some('>') => self.at += 1,
                '|' if self.peek(1) != Some('|') => {
                    self.at += 1;
                    self.eat('&');
                    self.end(&mut commands, &mut command);
                    command.piped = true;
                }
                ';' | '&' | '|' | ')' => {
                    self.at += 1;
                    self.eat(c);
                    self.end(&mut commands, &mut command);
                }
                '(' => {
                    self.at += 1;
                    self.group();
                }
                '<' | '>' if self.peek(1) == Some('(') => {
                    let word = self.word();
                    command.words.push(word);
                }
                '<' => self.input(&mut command, commands.len(), &mut heredocs),
                '>' => {
                    while self.peek(0).is_some_and(|c| ">|&".contains(c)) {
                        self.at += 1;
                    }
                    self.argument();
                }
                _ => self.add_word(&mut command),
            }
        }
        self.end(&mut commands, &mut command);
        self.run(commands)
    }

    /// The commands of a subshell, whose directory does not outlive it.
    fn group(&mut self) -> Option<Word> {
        if self.depth == DEPTH_MAX {
            return None;
        }
        let directory = self.directory.clone();
        self.depth += 1;
        let output = self.list(Some(')'));
        self.depth -= 1;
        self.directory = directory;
        output
    }

    /// The command is whole. What it changes for the next ones is known here,
    /// because the ones in parentheses run as they are read.
    fn end(&mut self, commands: &mut Vec<Command>, command: &mut Command) {
        if command.words.is_empty() && command.input.is_none() {
            // What comes after a `|` can be in the next line.
            return;
        }
        let mut command = mem::take(command);
        command.directory = self.directory.clone();
        if let [cd, directory] = command.words.as_slice()
            && ["cd", "pushd"].contains(&cd.text.as_str())
            && directory.text != "-"
        {
            self.directory = join(&self.directory, &directory.text);
        }
        commands.push(command);
    }

    fn add_word(&mut self, command: &mut Command) {
        let start = self.at;
        let word = self.word();
        if self.at == start {
            // Nothing that a word can have: it is not left for ever.
            self.at += 1;
            return;
        }
        let raw = &self.text[start..self.at];
        if self.peek(0).is_some_and(|c| c == '<' || c == '>') && raw.iter().all(char::is_ascii_digit) {
            // The number of a redirection, like `2>&1`.
            return;
        }
        let first = command.words.first().map(|word| word.text.as_str());
        let declares = matches!(first, Some("export" | "declare" | "local" | "readonly" | "typeset"));
        if (first.is_none() || declares)
            && let Some((name, value)) = assignment(&word.text)
        {
            let (name, value) = (name.to_owned(), word.value(value));
            self.variables.insert(name, value);
            if first.is_none() {
                return;
            }
        }
        command.words.push(word);
    }

    /// The word after a redirection.
    fn argument(&mut self) -> Word {
        while self.peek(0).is_some_and(|c| c == ' ' || c == '\t') {
            self.at += 1;
        }
        self.word()
    }

    /// What comes from `<`, `<<` or `<<<`.
    fn input(&mut self, command: &mut Command, index: usize, heredocs: &mut Vec<Heredoc>) {
        self.at += 1;
        if !self.eat('<') {
            if self.eat('&') {
                self.argument();
                return;
            }
            self.eat('>');
            let file = self.argument().text;
            let file = join(&self.directory, &file);
            command.input = Some(Word { files: vec![file], ..Word::default() });
        } else if self.eat('<') {
            command.input = Some(self.argument());
        } else {
            let strip_tabs = self.eat('-');
            let start = self.at;
            let end = self.argument().text;
            let literal = self.text[start..self.at].iter().any(|c| "'\"\\".contains(*c));
            heredocs.push(Heredoc { command: index, end, strip_tabs, literal });
            // The command may be nothing else.
            command.input.get_or_insert_default();
        }
    }

    fn heredoc(&mut self, heredoc: &Heredoc) -> Word {
        let mut body = String::new();
        while self.at < self.text.len() {
            let rest = &self.text[self.at..];
            let length = rest.iter().position(|c| *c == '\n').unwrap_or(rest.len());
            let line: String = rest[..length].iter().collect();
            self.at = (self.at + length + 1).min(self.text.len());
            let line = if heredoc.strip_tabs { line.trim_start_matches('\t') } else { &line };
            if line.trim_end_matches('\r') == heredoc.end {
                break;
            }
            body.push_str(line);
            body.push('\n');
        }
        if heredoc.literal {
            return Word { text: body, ..Word::default() };
        }
        self.nested(&body, |shell| {
            let mut word = Word::default();
            shell.expanded(&mut word, None);
            word
        })
    }

    fn word(&mut self) -> Word {
        let mut word = Word::default();
        while let Some(c) = self.peek(0) {
            match c {
                '<' | '>' if word.text.is_empty() && self.peek(1) == Some('(') => {
                    self.at += 2;
                    word = self.group().unwrap_or_default();
                    word.is_file = true;
                    return word;
                }
                ' ' | '\t' | '\r' | '\n' | ';' | '&' | '|' | '(' | ')' | '<' | '>' => break,
                '\'' => {
                    self.at += 1;
                    while let Some(c) = self.next().filter(|c| *c != '\'') {
                        word.text.push(c);
                    }
                }
                '"' => {
                    self.at += 1;
                    self.expanded(&mut word, Some('"'));
                }
                '\\' => {
                    self.at += 1;
                    word.text.extend(self.next().filter(|c| *c != '\n'));
                }
                '$' if self.peek(1) == Some('\'') => {
                    self.at += 2;
                    self.escaped(&mut word);
                }
                '$' if self.peek(1) == Some('"') => self.at += 1,
                '$' => self.dollar(&mut word),
                '`' => self.backquotes(&mut word),
                _ => {
                    self.at += 1;
                    word.text.push(c);
                }
            }
        }
        word
    }

    /// Between double quotes, or the text of a heredoc if nothing closes it.
    fn expanded(&mut self, word: &mut Word, close: Option<char>) {
        while let Some(c) = self.peek(0) {
            match c {
                _ if Some(c) == close => {
                    self.at += 1;
                    return;
                }
                '\\' if self.peek(1).is_some_and(|c| "$`\"\\\n".contains(c)) => {
                    self.at += 1;
                    word.text.extend(self.next().filter(|c| *c != '\n'));
                }
                '$' => self.dollar(word),
                '`' => self.backquotes(word),
                _ => {
                    self.at += 1;
                    word.text.push(c);
                }
            }
        }
    }

    /// `$'…'`
    fn escaped(&mut self, word: &mut Word) {
        while let Some(c) = self.next().filter(|c| *c != '\'') {
            let c = if c == '\\' { self.next().map(unescape) } else { Some(c) };
            word.text.extend(c);
        }
    }

    /// `$(…)`, `$NAME` or `${NAME}`. What is not known stays as it is written.
    fn dollar(&mut self, word: &mut Word) {
        let start = self.at;
        self.at += 1;
        let known = if self.eat('(') {
            self.group().map(trim_end)
        } else {
            let braces = self.eat('{');
            let name = self.at;
            while self.peek(0).is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                self.at += 1;
            }
            let name: String = self.text[name..self.at].iter().collect();
            let whole = !braces || self.eat('}');
            self.variables.get(&name).filter(|_| whole).cloned()
        };
        match known.filter(|known| word.text.len() + known.text.len() <= WORD_MAX) {
            Some(known) => word.append(known),
            None => word.text.extend(&self.text[start..self.at]),
        }
    }

    fn backquotes(&mut self, word: &mut Word) {
        let start = self.at;
        self.at += 1;
        let mut script = String::new();
        while let Some(c) = self.next().filter(|c| *c != '`') {
            let escapes = c == '\\' && self.peek(0).is_some_and(|c| "`$\\".contains(c));
            script.extend(if escapes { self.next() } else { Some(c) });
        }
        match self.script(&script).map(trim_end) {
            Some(known) => word.append(known),
            None => word.text.extend(&self.text[start..self.at]),
        }
    }

    /// Looks at what each command would write. The output of all of them, if
    /// it is known.
    fn run(&mut self, commands: Vec<Command>) -> Option<Word> {
        let mut output = Some(Word::default());
        let mut last: Option<Word> = None;
        let mut commands = commands.into_iter().peekable();
        while let Some(mut command) = commands.next() {
            if command.piped && command.input.is_none() {
                command.input = last.take();
            }
            let directory = mem::replace(&mut self.directory, mem::take(&mut command.directory));
            last = self.command(&command);
            self.directory = directory;
            if commands.peek().is_some_and(|next| next.piped) {
                continue;
            }
            output = output.zip(last.clone()).map(|(mut all, last)| {
                all.append(last);
                all
            });
        }
        output
    }

    fn command(&mut self, command: &Command) -> Option<Word> {
        let words = without_wrappers(&command.words);
        let (program, arguments) = words.split_first()?;
        let input = command.input.as_ref();
        match program.text.rsplit('/').next().unwrap_or_default() {
            "git" => self.git(arguments, input),
            "gh" => self.gh(arguments, input),
            "sh" | "bash" | "zsh" | "dash" | "ksh" => self.inner_shell(arguments, input),
            "eval" => {
                let script: Vec<_> = arguments.iter().map(|word| word.text.as_str()).collect();
                return self.script(&script.join(" "));
            }
            "cat" => return Some(cat(arguments, input, &self.directory)),
            "echo" | "printf" => return Some(echo(arguments)),
            // They don't write anything.
            "cd" | "pushd" | "export" | "set" | "true" | ":" => return Some(Word::default()),
            _ => {}
        }
        None
    }

    /// `sh -c '…'`, or a script that comes from its input.
    fn inner_shell(&mut self, arguments: &[Word], input: Option<&Word>) {
        let is_script = |word: &Word| {
            word.text.starts_with('-') && !word.text.starts_with("--") && word.text.contains('c')
        };
        let script = match arguments.iter().position(is_script) {
            Some(at) => arguments[at + 1..].iter().find(|word| !word.text.starts_with('-')),
            None => input.filter(|_| arguments.iter().all(|word| word.text.starts_with('-'))),
        };
        if let Some(script) = script {
            self.script(&script.text);
        }
    }

    fn git(&mut self, arguments: &[Word], input: Option<&Word>) {
        let mut directory = self.directory.clone();
        let mut arguments = arguments.iter();
        while let Some(word) = arguments.next() {
            match word.text.as_str() {
                "-C" => {
                    if let Some(into) = arguments.next() {
                        directory = join(&directory, &into.text);
                    }
                }
                "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env" | "--attr-source" => {
                    arguments.next();
                }
                "commit" => {
                    let found = options(arguments.as_slice(), commit_option, commit_letter);
                    return self.add(found, input, &directory);
                }
                option if option.starts_with('-') => {}
                _ => return,
            }
        }
    }

    fn gh(&mut self, arguments: &[Word], input: Option<&Word>) {
        let directory = self.directory.clone();
        let mut names: Vec<&str> = vec![];
        let mut arguments = arguments.iter();
        while names.len() < 2 {
            match arguments.next().map(|word| word.text.as_str()) {
                Some("-R" | "--repo") => drop(arguments.next()),
                Some(option) if option.starts_with('-') => {}
                Some(name) => names.push(name),
                None => return,
            }
        }
        if let ["pr", "create" | "new" | "edit"] = names[..] {
            let mut found = options(arguments.as_slice(), pr_option, pr_letter);
            for (_, value) in &mut found {
                // `-t=x` is `-t x` for gh.
                value.text = value.text.strip_prefix('=').unwrap_or(&value.text).to_owned();
            }
            self.add(found, input, &directory);
        }
    }

    fn add(&mut self, found: Vec<(Given, Word)>, input: Option<&Word>, directory: &str) {
        for (given, word) in found {
            match given {
                Given::Message => self.add_message(word),
                Given::Branch => {
                    // It may say whose it is: `owner:branch`.
                    let branch = word.text.rsplit(':').next().unwrap_or_default();
                    self.found.branches.push(branch.to_owned());
                }
                Given::File if word.is_file => self.add_message(word),
                Given::File if ["-", "/dev/stdin", "/dev/fd/0"].contains(&word.text.as_str()) => {
                    self.add_message(input.cloned().unwrap_or_default());
                }
                Given::File => self.found.files.push(join(directory, &word.text)),
                Given::Nothing | Given::Attached | Given::Other => {}
            }
        }
    }

    fn add_message(&mut self, word: Word) {
        let text = word.text.trim();
        if !text.is_empty() {
            self.found.messages.push(text.to_owned());
        }
        self.found.files.extend(word.files);
    }
}

/// What an option comes with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Given {
    Nothing,
    Message,
    File,
    Branch,
    /// A value that does not matter.
    Other,
    /// The same, but only if it is in the same word.
    Attached,
}

/// The values of the options, for the ones that have one.
fn options(arguments: &[Word], long: fn(&str) -> Given, short: fn(char) -> Given) -> Vec<(Given, Word)> {
    let mut found = vec![];
    let mut arguments = arguments.iter();
    while let Some(word) = arguments.next() {
        if word.text == "--" {
            break;
        }
        if let Some(option) = word.text.strip_prefix("--") {
            let (name, value) = option.split_once('=').map_or((option, None), |(name, v)| (name, Some(v)));
            let given = long(name);
            if given != Given::Nothing {
                let value = value.map(|value| word.value(value)).or_else(|| arguments.next().cloned());
                found.extend(value.map(|value| (given, value)));
            }
        } else if let Some(letters) = word.text.strip_prefix('-') {
            // Several can go together, and the value next to the last one.
            let options = letters.char_indices().map(|(at, c)| (short(c), &letters[at + c.len_utf8()..]));
            let Some((given, rest)) = options.into_iter().find(|(given, _)| *given != Given::Nothing) else {
                continue;
            };
            if given != Given::Attached {
                let is_next = rest.is_empty() && word.files.is_empty();
                let value = if is_next { arguments.next().cloned() } else { Some(word.value(rest)) };
                found.extend(value.map(|value| (given, value)));
            }
        }
    }
    found
}

fn commit_option(name: &str) -> Given {
    // Git takes the start of a name if no other one starts like that.
    let is = |option: &str, least: usize| name.len() >= least && option.starts_with(name);
    match name {
        _ if is("message", 1) || is("trailer", 2) => Given::Message,
        _ if is("file", 3) => Given::File,
        "author" | "date" | "cleanup" | "fixup" | "squash" | "template" | "reuse-message"
        | "reedit-message" | "pathspec-from-file" => Given::Other,
        _ => Given::Nothing,
    }
}

fn commit_letter(letter: char) -> Given {
    match letter {
        'm' => Given::Message,
        'F' => Given::File,
        'c' | 'C' | 't' => Given::Other,
        'S' | 'u' => Given::Attached,
        _ => Given::Nothing,
    }
}

fn pr_option(name: &str) -> Given {
    match name {
        "title" | "body" => Given::Message,
        "body-file" => Given::File,
        "head" => Given::Branch,
        "assignee" | "base" | "label" | "milestone" | "project" | "recover" | "reviewer" | "template"
        | "repo" | "add-assignee" | "add-label" | "add-project" | "add-reviewer" | "remove-assignee"
        | "remove-label" | "remove-project" | "remove-reviewer" => Given::Other,
        _ => Given::Nothing,
    }
}

fn pr_letter(letter: char) -> Given {
    match letter {
        't' | 'b' => Given::Message,
        'F' => Given::File,
        'H' => Given::Branch,
        'a' | 'B' | 'l' | 'm' | 'p' | 'r' | 'R' | 'T' => Given::Other,
        _ => Given::Nothing,
    }
}

/// From the program that really runs.
fn without_wrappers(mut words: &[Word]) -> &[Word] {
    while let [first, rest @ ..] = words {
        let text = first.text.as_str();
        let wraps = match text.rsplit('/').next().unwrap_or_default() {
            // Words of the shell before a command.
            "{" | "}" | "!" | "if" | "then" | "else" | "elif" | "while" | "until" | "do" | "time" => true,
            "command" | "builtin" | "exec" | "env" | "nohup" | "nice" | "sudo" | "rtk" => true,
            _ => assignment(text).is_some(),
        };
        if !wraps {
            break;
        }
        let options = rest.iter().take_while(|word| word.text.starts_with('-')).count();
        words = &rest[options..];
    }
    words
}

/// The name and the value of `NAME=value`.
fn assignment(text: &str) -> Option<(&str, &str)> {
    let (name, value) = text.split_once('=')?;
    let mut letters = name.chars();
    let starts = letters.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    (starts && letters.all(|c| c.is_ascii_alphanumeric() || c == '_')).then_some((name, value))
}

fn cat(arguments: &[Word], input: Option<&Word>, directory: &str) -> Word {
    let mut output = Word::default();
    let mut files =
        arguments.iter().filter(|word| word.text == "-" || !word.text.starts_with('-')).peekable();
    if files.peek().is_none() {
        return input.cloned().unwrap_or_default();
    }
    for file in files {
        if file.text == "-" {
            output.append(input.cloned().unwrap_or_default());
        } else if file.is_file {
            output.append(file.clone());
        } else {
            output.files.push(join(directory, &file.text));
        }
    }
    output
}

fn echo(arguments: &[Word]) -> Word {
    let mut output = Word::default();
    for word in arguments
        .iter()
        .skip_while(|word| ["-n", "-e", "-E", "-ne", "-en", "--"].contains(&word.text.as_str()))
    {
        if !output.text.is_empty() {
            output.text.push(' ');
        }
        output.append(word.clone());
    }
    output.text = output.text.replace("\\n", "\n");
    output
}

/// A command loses the end of its last line when it becomes a word.
fn trim_end(mut word: Word) -> Word {
    word.text.truncate(word.text.trim_end_matches('\n').len());
    word
}

fn unescape(c: char) -> char {
    match c {
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        _ => c,
    }
}

fn join(directory: &str, file: &str) -> String {
    if directory.is_empty() || file.starts_with(['/', '~']) {
        return file.to_owned();
    }
    format!("{}/{file}", directory.trim_end_matches('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn finds(command: &str, messages: &[&str], branches: &[&str], files: &[&str]) {
        let found = texts(command);
        assert_eq!(found.messages, messages, "messages of {command}");
        assert_eq!(found.branches, branches, "branches of {command}");
        assert_eq!(found.files, files, "files of {command}");
    }

    #[track_caller]
    fn says(command: &str, messages: &[&str]) {
        finds(command, messages, &[], &[]);
    }

    #[test]
    fn messages_in_every_shape() {
        for command in [
            "git commit -m 'fix: x'",
            "git commit -m \"fix: x\"",
            "git commit -m fix:\\ x",
            "git commit -m'fix: x'",
            "git commit -am 'fix: x'",
            "git commit -qam'fix: x'",
            "git commit --message 'fix: x'",
            "git commit --message='fix: x'",
            "git commit \"--message=fix: x\"",
            "git commit --mess 'fix: x'",
            "git commit --amend --no-edit -a -m 'fix: x' -- src",
            "git commit -m $'fix: x'",
            "git commit -m \"fix\"': x'",
            "git commit \\\n  -m 'fix: x'",
            "git commit -Sabc -uno -C HEAD -m 'fix: x'",
            "git commit --author 'better-code <a@b.c>' -m 'fix: x'",
            "/usr/bin/git commit -m 'fix: x'",
        ] {
            says(command, &["fix: x"]);
        }
        says(
            "git commit -m 'fix: x' -m 'because' --trailer 'Reviewed-by: Ana'",
            &["fix: x", "because", "Reviewed-by: Ana"],
        );
        says("git commit -m $'fix: x\\n\\nit\\'s'", &["fix: x\n\nit's"]);
        says("git commit -m 'a\n\nb'", &["a\n\nb"]);
    }

    #[test]
    fn only_the_arguments_count() {
        for command in [
            "cd ~/better-code && git commit -m \"fix: x\"",
            "cd ~/better-code; git add . && git commit -m 'fix: x' && git push origin bcode/x",
            "BC_HOME=/tmp/better-code git commit -m 'fix: x'",
            "env BC_HOME=/tmp git commit -m 'fix: x'",
            "git -C ~/better-code commit -m 'fix: x'",
            "git -c user.name=better-code --no-pager commit -m 'fix: x'",
            "(cd better-code && git commit -m 'fix: x')",
            "if true; then git commit -m 'fix: x'; fi",
            "{ git commit -m 'fix: x'; } 2>&1 | tee better-code.log",
            "git commit -m 'fix: x' > better-code.log 2>&1",
            "git commit -m 'fix: x' &> better-code.log",
            "git commit -m 'fix: x' # better-code",
            "git commit -m 'fix: x' better-code/a.rs",
            "echo better-code\n# git commit -m no\ngit commit -m 'fix: x'\necho bcode note",
            "sudo -n rtk git commit -m 'fix: x' || echo 'better-code'",
        ] {
            says(command, &["fix: x"]);
        }
    }

    #[test]
    fn other_commands_say_nothing() {
        for command in [
            "",
            "git status",
            "git log --grep better-code -m x",
            "git commit",
            "git commit -a --amend --no-edit",
            "git commit -m",
            "echo git commit -m x",
            "echo 'git commit -m x'",
            "grep -m 1 commit git",
            "gh pr view -t x",
            "gh issue create -t x",
            "gh pr",
            "git commit -- -m x",
        ] {
            says(command, &[]);
        }
    }

    #[test]
    fn heredocs() {
        says(
            "git commit -m \"$(cat <<'EOF'\nfix: it's (x)\n\nCo-Authored-By: Claude\nEOF\n)\" && git push",
            &["fix: it's (x)\n\nCo-Authored-By: Claude"],
        );
        says("git commit -F - <<EOF\nfix: x\nEOF\ngit commit -m 'fix: y'", &["fix: x", "fix: y"]);
        says("git commit -F- <<-\"END OF\" && git push\n\tfix: x\n\tEND OF\necho y", &["fix: x"]);
        says("cat <<EOF | git commit --file=-\nfix: x\nEOF\n", &["fix: x"]);
        says("cat <<'EOF' |\nfix: x\nEOF\ngit commit -F /dev/stdin", &["fix: x"]);
        says("git commit -F - <<< 'fix: x'", &["fix: x"]);
        says("N=12\ngit commit -F - <<EOF\nfix: \"x\" $N \\$N $M\nEOF", &["fix: \"x\" 12 $N $M"]);
        says("git commit -F - <<'EOF'\nfix: $N", &["fix: $N"]);
        // The body of another command is not a message, nor a script.
        says("cat > a.sh <<'EOF'\ngit commit -m no\nEOF\ngit commit -m yes", &["yes"]);
        says("bash <<'EOF'\ngit commit -m yes\nEOF", &["yes"]);
    }

    #[test]
    fn messages_from_other_commands() {
        says("echo 'fix: x' | git commit -F -", &["fix: x"]);
        says("printf 'fix: x\\n\\nwhy' | git commit -F -", &["fix: x\n\nwhy"]);
        says("git commit -F <(echo 'fix: x')", &["fix: x"]);
        says("git commit -m \"$(echo 'fix: x')\"", &["fix: x"]);
        says("git commit -m \"`echo 'fix: x'`\"", &["fix: x"]);
        says("MSG='fix: x'; git commit -m \"$MSG\" -m \"${MSG}!\"", &["fix: x", "fix: x!"]);
        says("export M=$(cat <<'EOF'\nfix: x\nEOF\n)\ngit commit -m \"$M\"", &["fix: x"]);
        // What is not known is told as it is written.
        says("git commit -m \"$(make-message better-code)\"", &["$(make-message better-code)"]);
        says("git commit -m \"v${VERSION:-1} $1\"", &["v${VERSION:-1} $1"]);
        says("OUT=$(git commit -m 'fix: x' 2>&1); echo $OUT", &["fix: x"]);
        says("bash -lc \"git commit -m 'fix: x'\"", &["fix: x"]);
        says("eval \"git commit -m 'fix: x'\"", &["fix: x"]);
    }

    #[test]
    fn files_with_messages() {
        let files = |command, files: &[&str]| finds(command, &[], &[], files);
        files("git commit -F msg.txt", &["msg.txt"]);
        files("git commit -aFmsg.txt", &["msg.txt"]);
        files("git commit --file=/tmp/msg.txt", &["/tmp/msg.txt"]);
        files("git commit -m \"$(cat msg.txt)\"", &["msg.txt"]);
        files("git commit --message=\"$(cat msg.txt)\"", &["msg.txt"]);
        files("git commit -m\"$(cat msg.txt)\"", &["msg.txt"]);
        files("git commit -F - < msg.txt", &["msg.txt"]);
        files("cat msg.txt | git commit -F -", &["msg.txt"]);
        files("cd api && git -C sub commit -F msg.txt", &["api/sub/msg.txt"]);
        files("(cd api && git commit -F a.txt); git commit -F b.txt", &["api/a.txt", "b.txt"]);
        files("cd ~/x && git commit -F ~/msg.txt", &["~/msg.txt"]);
        files("cd api && sh -c 'cd sub && git commit -F a.txt' && cd ..", &["api/sub/a.txt"]);
        finds("gh pr create --title t --body-file body.md", &["t"], &[], &["body.md"]);
    }

    #[test]
    fn pull_requests() {
        finds("gh pr create -t 'fix: x' -b 'why' -H claude/x", &["fix: x", "why"], &["claude/x"], &[]);
        finds(
            "gh pr create --title='fix: x' --head=ana:feat/x --fill -B main",
            &["fix: x"],
            &["feat/x"],
            &[],
        );
        finds("gh -R o/r pr edit 12 --body \"$(cat <<'EOF'\n## What\nEOF\n)\"", &["## What"], &[], &[]);
        finds("gh pr new -dt x -b=y --label better-code", &["x", "y"], &[], &[]);
        finds("git push -u origin x && gh pr create --body-file - <<EOF\nwhy\nEOF", &["why"], &[], &[]);
        finds("gh pr edit --add-label -t -F body.md", &[], &[], &["body.md"]);
    }

    #[test]
    fn odd_commands_do_not_hang() {
        for command in [
            "git commit -m 'x",
            "git commit -m \"x $(cat <<EOF",
            "git commit -m \"$(",
            "git commit -m `",
            "<<",
            "< > | & ; ) (",
            "$",
            "\\",
            "git commit -m \\",
            "$'\\",
            "((((1+1))))",
            "case x in a) git commit -m y;; esac",
        ] {
            texts(command);
        }
        for deep in ["(", "$(", "\"$(", "<(", "`", "a=$(", "sh -c '"] {
            texts(&deep.repeat(20_000));
        }
        let doubled = "a=xxxxxxxxxx; ".to_owned() + &"a=$a$a; ".repeat(100) + "git commit -m y";
        says(&doubled, &["y"]);
        says("case x in a) git commit -m y;; esac", &["y"]);
        says(&format!("{}git commit -m deep", "( ".repeat(100)), &["deep"]);
    }
}
