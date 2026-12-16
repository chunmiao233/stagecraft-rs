use std::error::Error;
use std::fmt;

/// Classification of failures used to determine the process exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// Invalid command-line usage.
    Usage,
    /// Invalid configuration or configuration discovery failure.
    Config,
    /// A linting/formatting task failed.
    Task,
    /// A Git operation or repository validation failed.
    Git,
}

impl ErrorKind {
    /// Maps the error class to the exit code required by the SPEC.
    pub const fn exit_code(self) -> i32 {
        match self {
            Self::Usage | Self::Config => 2,
            Self::Task | Self::Git => 1,
        }
    }

    /// Returns whether this is a configuration or usage error.
    pub const fn is_config_or_usage(self) -> bool {
        matches!(self, Self::Usage | Self::Config)
    }
}

/// Application error carrying its class, contextual messages, and optional source.
#[derive(Debug)]
pub struct StagecraftError {
    kind: ErrorKind,
    message: String,
    contexts: Vec<String>,
    source: Option<Box<dyn Error + Send + Sync + 'static>>,
}

/// Alias for callers that prefer the shorter application-error name.
pub type AppError = StagecraftError;

/// Convenience result type used throughout the application.
pub type Result<T> = std::result::Result<T, StagecraftError>;

impl StagecraftError {
    fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            contexts: Vec::new(),
            source: None,
        }
    }

    /// Creates a command-line usage error (exit code 2).
    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Usage, message)
    }

    /// Creates a configuration error (exit code 2).
    pub fn config(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Config, message)
    }

    /// Creates a task execution error (exit code 1).
    pub fn task(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Task, message)
    }

    /// Creates a Git/repository error (exit code 1).
    pub fn git(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Git, message)
    }

    /// Adds an outer context message. Contexts are displayed outermost first.
    pub fn with_context(mut self, context: impl Into<String>) -> Self {
        self.contexts.push(context.into());
        self
    }

    /// Attaches an underlying error as the source of this error.
    pub fn with_source(mut self, source: impl Error + Send + Sync + 'static) -> Self {
        self.source = Some(Box::new(source));
        self
    }

    /// Returns the error classification.
    pub const fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Returns the error classification.
    pub const fn category(&self) -> ErrorKind {
        self.kind
    }

    /// Maps this error to the required process exit code.
    pub const fn exit_code(&self) -> i32 {
        self.kind.exit_code()
    }

    /// Returns the primary error message without added contexts.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Returns context messages in insertion order (innermost to outermost).
    pub fn contexts(&self) -> &[String] {
        &self.contexts
    }

    /// Returns whether this error belongs to the configuration/usage class.
    pub const fn is_config_or_usage(&self) -> bool {
        self.kind.is_config_or_usage()
    }
}

impl fmt::Display for StagecraftError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut wrote_part = false;

        for context in self.contexts.iter().rev() {
            if wrote_part {
                formatter.write_str(": ")?;
            }
            formatter.write_str(context)?;
            wrote_part = true;
        }

        if wrote_part {
            formatter.write_str(": ")?;
        }
        formatter.write_str(&self.message)?;

        let mut current = <Self as Error>::source(self);
        while let Some(error) = current {
            formatter.write_str(": ")?;
            fmt::Display::fmt(error, formatter)?;
            current = error.source();
        }

        Ok(())
    }
}

impl Error for StagecraftError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.source
            .as_deref()
            .map(|source| source as &(dyn Error + 'static))
    }
}
