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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SecretMount {
    pub id: String,
    pub target: String,
    pub env: Option<String>,
    pub required: bool,
}

/// Values are unexpanded here; variable substitution happens in `plan`, where ARG/ENV scope is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Instr {
    From(Base),
    Run { cmd: CmdForm, secrets: Vec<SecretMount> },
    Copy { srcs: Vec<String>, dest: String, chown: Option<String>, chmod: Option<String>, add: bool },
    Env(Vec<(String, String)>),
    Arg(Vec<(String, Option<String>)>),
    Workdir(String),
    User(String),
    Cmd(CmdForm),
    Entrypoint(CmdForm),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub line: usize,
    /// The instruction as written, continuations joined, trimmed.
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
