//! Adapted from the Corint Decision precedence parser.
use super::{err, json, matches_type, number, Error, Result, V as Value};
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Operator {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    In,
    NotIn,
    Contains,
    NotContains,
    StartsWith,
    EndsWith,
    Regex,
}
impl Operator {
    pub fn symbol(self) -> &'static str {
        use Operator::*;
        match self {
            Add => "+",
            Sub => "-",
            Mul => "*",
            Div => "/",
            Mod => "%",
            Eq => "==",
            Ne => "!=",
            Lt => "<",
            Le => "<=",
            Gt => ">",
            Ge => ">=",
            And => "&&",
            Or => "||",
            In => "in",
            NotIn => "not in",
            Contains => "contains",
            NotContains => "not contains",
            StartsWith => "starts_with",
            EndsWith => "ends_with",
            Regex => "regex",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UnaryOperator {
    Not,
    Negate,
}
/// Shared call signatures for compilation and evaluation. The parser only checks syntax.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    Exists,
    Min,
    Max,
    Abs,
    Sqrt,
    Ceil,
    Floor,
    Round,
    Trunc,
    Length,
    Trim,
    Lower,
    Upper,
    Size,
    Intersects,
    Subset,
}
impl Builtin {
    pub fn resolve(name: &str, count: usize) -> Result<Self> {
        use Builtin::*;
        let (function, arity) = match name {
            "exists" => (Exists, 1),
            "min" => (Min, 2),
            "max" => (Max, 2),
            "abs" => (Abs, 1),
            "sqrt" => (Sqrt, 1),
            "ceil" => (Ceil, 1),
            "floor" => (Floor, 1),
            "round" => (Round, 1),
            "trunc" => (Trunc, 1),
            "length" => (Length, 1),
            "trim" => (Trim, 1),
            "lower" => (Lower, 1),
            "upper" => (Upper, 1),
            "size" => (Size, 1),
            "intersects" => (Intersects, 2),
            "subset" => (Subset, 2),
            _ => return Err(err("E_INVALID_REF", format!("unknown function {name}"))),
        };
        if arity != count {
            return Err(err(
                "E_TYPE",
                format!("{name} expects {arity} argument(s), got {count}"),
            ));
        }
        Ok(function)
    }

    pub fn numeric(self) -> bool {
        use Builtin::*;
        matches!(self, Min | Max | Abs | Sqrt | Ceil | Floor | Round | Trunc)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expression {
    Literal(Value),
    FieldAccess(Vec<String>),
    Call(String, Vec<Self>),
    Binary(Box<Self>, Operator, Box<Self>),
    Unary(UnaryOperator, Box<Self>),
}
fn render(expr: &Expression, nested: bool) -> String {
    use Expression as E;
    use UnaryOperator::{Negate, Not};
    match expr {
        E::Literal(v) => v.to_string(),
        E::FieldAccess(parts) => parts.join(".").replace(".[", "["),
        E::Call(name, args) => {
            let args = args
                .iter()
                .map(|arg| render(arg, false))
                .collect::<Vec<_>>();
            format!("{name}({})", args.join(", "))
        }
        E::Unary(op, arg) => {
            let op = match op {
                Not => "!",
                Negate => "-",
            };
            format!("{op}{}", render(arg, true))
        }
        E::Binary(l, op, r) => {
            let text = format!("{} {} {}", render(l, true), op.symbol(), render(r, true));
            if nested {
                format!("({text})")
            } else {
                text
            }
        }
    }
}
impl Expression {
    /// Canonical policy syntax for compiler suggestions and runtime operands.
    pub fn render(&self) -> String {
        render(self, false)
    }

    /// Direct null guards on request variables and Service results.
    pub fn variable_null_path(&self) -> Option<&[String]> {
        let Self::Binary(left, Operator::Eq | Operator::Ne, right) = self else {
            return None;
        };
        match (left.as_ref(), right.as_ref()) {
            (Self::FieldAccess(path), Self::Literal(Value::Null))
            | (Self::Literal(Value::Null), Self::FieldAccess(path))
                if path.len() >= 2
                    && matches!(path[0].as_str(), "vars" | "service" | "model" | "graph") =>
            {
                Some(path)
            }
            _ => None,
        }
    }

    fn binary(l: Self, op: Operator, r: Self) -> Self {
        Self::Binary(Box::new(l), op, Box::new(r))
    }
    fn unary(op: UnaryOperator, x: Self) -> Self {
        Self::Unary(op, Box::new(x))
    }
}
fn check_ast_depth(x: &Expression) -> Result<()> {
    let mut todo = vec![(x, 1)];
    while let Some((x, n)) = todo.pop() {
        if n > 128 {
            return Err(invalid("AST exceeds 128 levels"));
        }
        match x {
            Expression::Binary(l, _, r) => {
                todo.push((l, n + 1));
                todo.push((r, n + 1))
            }
            Expression::Unary(_, y) => todo.push((y, n + 1)),
            Expression::Call(_, a) => todo.extend(a.iter().map(|v| (v, n + 1))),
            _ => {}
        }
    }
    Ok(())
}
pub fn array_index(s: &str) -> Option<u32> {
    if s.len() > 1 && s.starts_with('0') || !s.bytes().all(|x| x.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}
/// Object fields and zero-based array indices in a Service response.
pub fn mapping_value<'a>(mut value: &'a Value, path: &str) -> Result<&'a Value> {
    for field in path.split('.') {
        let mut parts = field.split('[');
        let name = parts.next().unwrap();
        if name.is_empty() || name.contains(']') || name.contains('*') || name.starts_with('$') {
            return Err(invalid("invalid mapping field"));
        }
        value = &value[name];
        for part in parts {
            let i = part
                .strip_suffix(']')
                .and_then(array_index)
                .ok_or_else(|| invalid("invalid mapping index"))?;
            value = &value[i as usize];
        }
    }
    Ok(value)
}
pub struct ExpressionParser;

impl ExpressionParser {
    pub fn parse(input: &str) -> Result<Expression> {
        Self::parse_tokens(lex(input)?)
    }

    /// A predicate has a single provider field on the left. Normalize only
    /// the operator token, leaving field names and quoted data untouched.
    pub fn predicate(input: &str) -> Result<Expression> {
        let mut tokens = lex(input)?;
        let mut pos = 1;
        while tokens.get(pos) == Some(&Token::Dot) {
            pos += 2;
        }
        if let Some(Token::Word(op)) = tokens.get_mut(pos) {
            match op.as_str() {
                "matches" => *op = "regex".into(),
                "regex" => return Err(invalid("use matches in Feature filters")),
                _ => (),
            }
        }
        Self::parse_tokens(tokens)
    }

    fn parse_tokens(tokens: Vec<Token>) -> Result<Expression> {
        let mut parser = Parser {
            tokens,
            position: 0,
            depth: 0,
            groups: 0,
        };
        let expression = parser.expression(1)?;
        if parser.peek().is_some() {
            return Err(invalid("Unexpected trailing token"));
        }
        Ok(expression)
    }
}

fn invalid(message: impl Into<String>) -> Error {
    {
        let msg = message.into();
        err(
            if msg.contains("exceeds") {
                "E_EXPRESSION_LIMIT"
            } else {
                "E_INVALID_EXPRESSION"
            },
            msg,
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Word(String),
    Number(String),
    String(String),
    Op(Operator),
    Not,
    Dot,
    Comma,
    Open,
    Close,
    ArrayOpen,
    ArrayClose,
}

// All slicing uses character boundaries. Quoted content is consumed as a single
// token before recognizing punctuation, keywords or operators.
fn lex(input: &str) -> Result<Vec<Token>> {
    let mut chars = input.char_indices().peekable();
    let mut tokens = Vec::new();
    while let Some((start, c)) = chars.next() {
        let token = match c {
            c if c.is_whitespace() => continue,
            '\'' | '"' => {
                let quote = c;
                let mut value = String::new();
                let mut closed = false;
                while let Some((_, c)) = chars.next() {
                    if c == quote {
                        closed = true;
                        break;
                    }
                    if c != '\\' {
                        if c.is_control() {
                            return Err(invalid("Control characters in strings must be escaped"));
                        }
                        value.push(c);
                        continue;
                    }
                    let (_, escaped) = chars
                        .next()
                        .ok_or_else(|| invalid("Incomplete string escape"))?;
                    value.push(match escaped {
                        '\\' => '\\',
                        '"' => '"',
                        '\'' => '\'',
                        '/' => '/',
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        'b' => '\u{0008}',
                        'f' => '\u{000c}',
                        'u' => {
                            let first = hex_quad(&mut chars)?;
                            let scalar = if (0xd800..=0xdbff).contains(&first) {
                                if chars.next().map(|(_, c)| c) != Some('\\')
                                    || chars.next().map(|(_, c)| c) != Some('u')
                                {
                                    return Err(invalid("Missing low Unicode surrogate"));
                                }
                                let second = hex_quad(&mut chars)?;
                                if !(0xdc00..=0xdfff).contains(&second) {
                                    return Err(invalid("Invalid low Unicode surrogate"));
                                }
                                0x10000 + ((first - 0xd800) << 10) + second - 0xdc00
                            } else {
                                first
                            };
                            char::from_u32(scalar)
                                .ok_or_else(|| invalid("Invalid Unicode escape"))?
                        }
                        _ => return Err(invalid(format!("Unknown string escape: \\{escaped}"))),
                    });
                }
                if !closed {
                    return Err(invalid("Unterminated string"));
                }
                Token::String(value)
            }
            c if c.is_ascii_digit() => {
                while chars.peek().is_some_and(|(_, c)| c.is_ascii_digit()) {
                    chars.next();
                }
                if chars.peek().is_some_and(|(_, c)| *c == '.') {
                    chars.next();
                    while chars.peek().is_some_and(|(_, c)| c.is_ascii_digit()) {
                        chars.next();
                    }
                }
                if chars.peek().is_some_and(|(_, c)| matches!(c, 'e' | 'E')) {
                    chars.next();
                    if chars.peek().is_some_and(|(_, c)| matches!(c, '+' | '-')) {
                        chars.next();
                    }
                    let mut digits = 0;
                    while chars.peek().is_some_and(|(_, c)| c.is_ascii_digit()) {
                        chars.next();
                        digits += 1;
                    }
                    if digits == 0 {
                        return Err(invalid("Missing exponent digits"));
                    }
                }
                let end = chars.peek().map(|(i, _)| *i).unwrap_or(input.len());
                Token::Number(input[start..end].into())
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                while chars
                    .peek()
                    .is_some_and(|(_, c)| c.is_ascii_alphanumeric() || *c == '_')
                {
                    chars.next();
                }
                let end = chars.peek().map(|(i, _)| *i).unwrap_or(input.len());
                Token::Word(input[start..end].into())
            }
            '.' => Token::Dot,
            ',' => Token::Comma,
            '(' => Token::Open,
            ')' => Token::Close,
            '[' => Token::ArrayOpen,
            ']' => Token::ArrayClose,
            '+' => Token::Op(Operator::Add),
            '-' => Token::Op(Operator::Sub),
            '*' => Token::Op(Operator::Mul),
            '/' => Token::Op(Operator::Div),
            '%' => Token::Op(Operator::Mod),
            '=' | '!' | '<' | '>' | '&' | '|' => {
                let paired = chars
                    .peek()
                    .is_some_and(|(_, next)| *next == if c == '&' || c == '|' { c } else { '=' });
                if paired {
                    chars.next();
                }
                match (c, paired) {
                    ('=', true) => Token::Op(Operator::Eq),
                    ('!', true) => Token::Op(Operator::Ne),
                    ('<', true) => Token::Op(Operator::Le),
                    ('>', true) => Token::Op(Operator::Ge),
                    ('&', true) => Token::Op(Operator::And),
                    ('|', true) => Token::Op(Operator::Or),
                    ('<', false) => Token::Op(Operator::Lt),
                    ('>', false) => Token::Op(Operator::Gt),
                    ('!', false) => Token::Not,
                    _ => return Err(invalid(format!("Invalid operator at byte {start}"))),
                }
            }
            _ => {
                return Err(invalid(format!(
                    "Unexpected character at byte {start}: {c}"
                )))
            }
        };
        if tokens.len() >= 4096 {
            return Err(invalid("Expression exceeds 4096 tokens"));
        }
        tokens.push(token);
    }
    Ok(tokens)
}

fn hex_quad(chars: &mut impl Iterator<Item = (usize, char)>) -> Result<u32> {
    let mut value = 0;
    for _ in 0..4 {
        let digit = chars
            .next()
            .and_then(|(_, c)| c.to_digit(16))
            .ok_or_else(|| invalid("Unicode escapes require four hexadecimal digits"))?;
        value = value * 16 + digit;
    }
    Ok(value)
}

struct Parser {
    tokens: Vec<Token>,
    position: usize,
    depth: usize,
    groups: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.position)
    }
    fn take(&mut self) -> Result<Token> {
        let token = self
            .peek()
            .cloned()
            .ok_or_else(|| invalid("Expected an expression"))?;
        self.position += 1;
        Ok(token)
    }
    fn expect(&mut self, expected: Token) -> Result<()> {
        if self.take()? != expected {
            return Err(invalid(format!("Expected {expected:?}")));
        }
        Ok(())
    }

    fn binary(&self) -> Option<(Operator, u8, usize)> {
        let (op, width) = match self.peek()? {
            Token::Op(op) => (*op, 1),
            Token::Word(word) => (
                match word.as_str() {
                    "in" => Operator::In,
                    "not_in" => Operator::NotIn,
                    "not" => {
                        let Token::Word(next) = self.tokens.get(self.position + 1)? else {
                            return None;
                        };
                        let op = match next.as_str() {
                            "in" => Operator::NotIn,
                            "contains" => Operator::NotContains,
                            _ => return None,
                        };
                        return Some((op, 4, 2));
                    }
                    "contains" => Operator::Contains,
                    "starts_with" => Operator::StartsWith,
                    "ends_with" => Operator::EndsWith,
                    "regex" => Operator::Regex,
                    _ => return None,
                },
                1,
            ),
            _ => return None,
        };
        let precedence = match op {
            Operator::Or => 1,
            Operator::And => 2,
            Operator::Eq | Operator::Ne => 3,
            Operator::Add | Operator::Sub => 5,
            Operator::Mul | Operator::Div | Operator::Mod => 6,
            _ => 4,
        };
        Some((op, precedence, width))
    }

    fn expression(&mut self, minimum: u8) -> Result<Expression> {
        self.depth += 1;
        // A valid path may contain both 128 AST nodes and 128 groups.
        // Bound recursion before building the tree, then check each limit separately.
        if self.depth > 256 {
            return Err(invalid("Expression nesting exceeds 128"));
        }
        let result = self.expression_inner(minimum);
        self.depth -= 1;
        if let Ok(expr) = &result {
            check_ast_depth(expr)?;
        }
        result
    }

    fn expression_inner(&mut self, minimum: u8) -> Result<Expression> {
        let mut left = self.primary()?;
        let mut last = 0;
        while let Some((op, precedence, width)) = self.binary() {
            if precedence < minimum {
                break;
            }
            if matches!(precedence, 3 | 4) && last == precedence {
                return Err(invalid("Chained comparisons"));
            }
            last = precedence;
            self.position += width;
            let right = self.expression(precedence + 1)?;
            left = Expression::binary(left, op, right);
            check_ast_depth(&left)?;
        }
        Ok(left)
    }

    fn primary(&mut self) -> Result<Expression> {
        match self.take()? {
            Token::Not => Ok(Expression::unary(UnaryOperator::Not, self.expression(7)?)),
            Token::Op(Operator::Sub) => {
                let operand = self.expression(7)?;
                Ok(Expression::unary(UnaryOperator::Negate, operand))
            }
            Token::Open => {
                self.groups += 1;
                if self.groups > 128 {
                    return Err(invalid("Grouping exceeds 128 levels"));
                }
                let value = self.expression(1)?;
                self.groups -= 1;
                self.expect(Token::Close)?;
                Ok(value)
            }
            Token::Word(name) if self.peek() == Some(&Token::Open) => {
                self.position += 1;
                let mut args = Vec::new();
                if self.peek() != Some(&Token::Close) {
                    loop {
                        args.push(self.expression(1)?);
                        if self.peek() != Some(&Token::Comma) {
                            break;
                        }
                        self.position += 1;
                    }
                }
                self.expect(Token::Close)?;
                Ok(Expression::Call(name, args))
            }
            atom => self.atom(atom),
        }
    }

    // Keep literal and field parsing off recursive frames.
    fn atom(&mut self, token: Token) -> Result<Expression> {
        match token {
            Token::Number(text) => {
                let v: Value =
                    serde_json::from_str(&text).map_err(|_| invalid("Invalid number"))?;
                if !text.contains(['.', 'E', 'e']) && !matches_type(&v, "INTEGER") {
                    return Err(invalid("Integer out of range"));
                }
                Ok(Expression::Literal(v))
            }
            Token::String(value) => Ok(Expression::Literal(Value::String(value))),
            Token::ArrayOpen => {
                let mut values = Vec::new();
                if self.peek() != Some(&Token::ArrayClose) {
                    loop {
                        if values.len() == 1024 {
                            return Err(invalid("Array exceeds 1024 items"));
                        }
                        let neg = self.peek() == Some(&Token::Op(Operator::Sub));
                        if neg {
                            self.position += 1
                        }
                        if !matches!(
                            self.peek(),
                            Some(Token::String(_) | Token::Number(_) | Token::Word(_))
                        ) {
                            return Err(invalid("Expected scalar"));
                        }
                        let token = self.take()?;
                        let Expression::Literal(mut value) = self.atom(token)? else {
                            return Err(invalid("Expected a literal"));
                        };
                        if neg {
                            value = if let Some(i) = value.as_i64() {
                                json!(-i)
                            } else {
                                number(-value.as_f64().ok_or_else(|| invalid("Expected number"))?)?
                            }
                        }
                        if value.is_null() {
                            return Err(invalid("null in array"));
                        }
                        values.push(value);
                        if self.peek() != Some(&Token::Comma) {
                            break;
                        }
                        self.position += 1;
                    }
                }
                self.expect(Token::ArrayClose)?;
                Ok(Expression::Literal(Value::Array(values)))
            }
            Token::Word(name) => {
                let mut fields = vec![name];
                while matches!(self.peek(), Some(Token::Dot | Token::ArrayOpen)) {
                    if self.peek() == Some(&Token::ArrayOpen) {
                        if fields.len() < 2
                            || !matches!(fields[0].as_str(), "facts" | "service" | "vars")
                        {
                            return Err(invalid(
                                "index requires a fact, service output or variable",
                            ));
                        }
                        self.position += 1;
                        let Token::Number(index) = self.take()? else {
                            return Err(invalid("expected array index"));
                        };
                        let index =
                            array_index(&index).ok_or_else(|| invalid("invalid array index"))?;
                        self.expect(Token::ArrayClose)?;
                        fields.push(format!("[{index}]"));
                        continue;
                    }
                    self.position += 1;
                    fields.push(match self.take()? {
                        Token::Word(word) => word,
                        _ => return Err(invalid("Expected field name after '.'")),
                    });
                }
                if fields.len() == 1 {
                    match fields[0].as_str() {
                        "true" => return Ok(Expression::Literal(Value::Bool(true))),
                        "false" => return Ok(Expression::Literal(Value::Bool(false))),
                        "null" => return Ok(Expression::Literal(Value::Null)),
                        _ => (),
                    }
                }
                Ok(Expression::FieldAccess(fields))
            }
            _ => Err(invalid("Expected expression")),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quoted_strings_are_atomic_and_unicode_safe() {
        for (text, value) in [
            (r#""中国""#, "中国"),
            (
                r#"'high-risk/a+b (x) && y, in [z]'"#,
                "high-risk/a+b (x) && y, in [z]",
            ),
            (r#""a\n\t\"b\\c""#, "a\n\t\"b\\c"),
            (r#""\u4e2d\u56fd\uD83D\uDE00""#, "中国😀"),
            (r#"'it\'s'"#, "it's"),
        ] {
            assert_eq!(
                ExpressionParser::parse(text).unwrap(),
                Expression::Literal(Value::String(value.into())),
                "{text}"
            );
        }
    }

    #[test]
    fn malformed_expressions_return_errors_without_panicking() {
        for text in [
            "",
            "中文 @",
            "\"中国",
            "'abc",
            r#""\uD800""#,
            r#""\uDC00""#,
            r#""\q""#,
            "1e-",
            "a = b",
            "a & b",
            "a ||",
            "(a",
            "a)",
            "a b",
            "[1,]",
            "f(1,)",
            "event..a",
        ] {
            assert!(ExpressionParser::parse(text).is_err(), "{text}");
        }
        assert!(
            ExpressionParser::parse(&format!("{}true{}", "(".repeat(129), ")".repeat(129)))
                .is_err()
        );
    }
}
