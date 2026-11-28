use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "name")]
pub enum Base {
    Boat,
    Snapshot(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "form", content = "value")]
pub enum CmdForm {
    Shell(String),
    Exec(Vec<String>),
    /// A lone `RUN <<EOF` whose body starts with `#!`: written to a file and executed, as in BuildKit.
    Script(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SecretMount {
    pub id: String,
    pub target: String,
    pub env: Option<String>,
    pub required: bool,
}

/// A BuildKit heredoc. `<<-` tabs are already stripped from `body`, which ends with a newline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Heredoc {
    pub name: String,
    /// `<<'EOF'` or `<<"EOF"`: COPY does not expand variables in the body.
    pub quoted: bool,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopySpec {
    /// Context paths, or URLs for ADD; told apart in `plan` once variables are expanded.
    pub srcs: Vec<String>,
    /// `COPY <<EOF`: inline files.
    pub heredocs: Vec<Heredoc>,
    pub dest: String,
    pub chown: Option<String>,
    pub chmod: Option<String>,
    /// `ADD --checksum=sha256:<hex>`, lowercase.
    pub checksum: Option<String>,
    pub add: bool,
}

/// Values are unexpanded here; variable substitution happens in `plan`, where ARG/ENV scope is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Instr {
    From(Base),
    Run { cmd: CmdForm, secrets: Vec<SecretMount> },
    Copy(CopySpec),
    Env(Vec<(String, String)>),
    Arg(Vec<(String, Option<String>)>),
    Workdir(String),
    User(String),
    Shell(Vec<String>),
    Cmd(CmdForm),
    Entrypoint(CmdForm),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub line: usize,
    /// The instruction as written, continuations joined, trimmed; heredoc bodies follow on their own lines.
    pub source: String,
    pub instr: Instr,
    /// A `# boat: checkpoint` comment follows this step.
    pub checkpoint: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Dockerfile {
    /// `ARG`s declared before `FROM`; only `FROM` may use them.
    pub pre_from_args: Vec<(String, Option<String>)>,
    pub steps: Vec<Step>,
    pub warnings: Vec<String>,
}
