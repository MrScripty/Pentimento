//! Matrices occupy four consecutive slots from the same bounded register file.
//! MaterialX uses row vectors. Its rows become glam columns, so composition
//! applies the left-hand operand first. Embed 3x3 matrices with a fourth axis
//! of (0,0,0,1) to preserve determinants and inverses.
use super::*;
use glam::Mat4;

pub(in crate::materialx) enum Matrix {
    Create([Slot; 4], bool),
    Add(Slot, Slot),
    Subtract(Slot, Slot),
    Multiply(Slot, Slot),
    Divide(Slot, Slot),
    Transpose(Slot),
    Invert(Slot),
}

pub(in crate::materialx) fn load(r: &[Vec4], i: Slot) -> Mat4 {
    Mat4::from_cols(r[i], r[i + 1], r[i + 2], r[i + 3])
}

/// Nothing for a matrix that flattens space, where rounding alone decides on the rest.
fn inverse(m: Mat4) -> Mat4 {
    let size = m.x_axis.length() * m.y_axis.length() * m.z_axis.length() * m.w_axis.length();
    if m.determinant().abs() <= 1e-6 * size {
        Mat4::ZERO
    } else {
        m.inverse()
    }
}

impl Matrix {
    pub(in crate::materialx) fn eval(&self, r: &[Vec4]) -> Mat4 {
        let matrix = |slot| load(r, slot);
        match *self {
            Self::Create(slots, extend) => {
                let [x, y, z, w] = slots.map(|slot| r[slot]);
                Mat4::from_cols(x, y, z, if extend { w.with_w(1.) } else { w })
            }
            Self::Add(a, b) => matrix(a) + matrix(b),
            Self::Subtract(a, b) => matrix(a) - matrix(b),
            Self::Multiply(a, b) => matrix(b) * matrix(a),
            Self::Divide(a, b) => inverse(matrix(b)) * matrix(a),
            Self::Transpose(i) => matrix(i).transpose(),
            Self::Invert(i) => inverse(matrix(i)),
        }
    }
}

impl Ports<'_, '_> {
    pub(super) fn matrix_input(&mut self, id: &str, t: &str, identity: bool) -> Result<Slot> {
        let size = match t {
            "matrix33" => 3,
            "matrix44" => 4,
            _ => return Err("expected matrix input".into()),
        };
        let mut columns = if identity {
            [Vec4::X, Vec4::Y, Vec4::Z, Vec4::W]
        } else {
            [Vec4::ZERO; 4]
        };
        if let Some(input) = self.inputs.remove(id) {
            if ty(input)? != t {
                return Err(format!("expected {t} for {id}"));
            }
            let (source, port) = self.c.source(input)?;
            if port.has_attribute("channels") || ty(source)? != t {
                return Err("invalid matrix connection".into());
            }
            if source != port {
                return self
                    .c
                    .slots
                    .get(&source.id())
                    .copied()
                    .ok_or_else(|| "missing matrix input".into());
            }
            let mut values = port
                .attribute("value")
                .ok_or("missing matrix literal")?
                .split(',');
            for column in &mut columns[..size] {
                for i in 0..size {
                    column[i] = values
                        .next()
                        .and_then(|v| v.trim().parse::<f32>().ok())
                        .filter(|v| v.is_finite())
                        .ok_or("invalid matrix literal")?;
                }
            }
            if values.next().is_some() {
                return Err("wrong matrix component count".into());
            }
        }
        if size == 3 {
            columns[3] = Vec4::W;
        }
        let base = self.c.code.len();
        for column in columns {
            self.c.emit(Op::Literal(column))?;
        }
        Ok(base)
    }

    pub(super) fn matrix_node(&mut self, kind: &str, t: &str) -> Result<Slot> {
        let small = t == "matrix33";
        let expr = match kind {
            "constant" => return self.matrix_input("value", t, true),
            "dot" => {
                self.text("note", "string", "")?;
                return self.matrix_input("in", t, true);
            }
            "creatematrix" => {
                let fallback = if small
                    || self.node.attribute("nodedef") == Some("ND_creatematrix_vector3_matrix44")
                {
                    "vector3"
                } else {
                    "vector4"
                };
                let vector = self
                    .inputs
                    .values()
                    .next()
                    .map(|v| ty(*v))
                    .transpose()?
                    .unwrap_or(fallback);
                if vector != "vector3" && (small || vector != "vector4") {
                    return Err("invalid matrix row type".into());
                }
                let mut slots = [0; 4];
                for (i, v) in [Vec4::X, Vec4::Y, Vec4::Z, Vec4::W].into_iter().enumerate() {
                    slots[i] = if small && i == 3 {
                        self.c.emit(Op::Literal(v))?
                    } else {
                        self.input(&format!("in{}", i + 1), vector, Op::Literal(v))?
                    };
                }
                Matrix::Create(slots, vector == "vector3")
            }
            "transpose" => Matrix::Transpose(self.matrix_input("in", t, true)?),
            "invertmatrix" => Matrix::Invert(self.matrix_input("in", t, true)?),
            "add" | "subtract" | "multiply" | "divide" => {
                let a = self.matrix_input("in1", t, true)?;
                if matches!(kind, "add" | "subtract")
                    && self
                        .inputs
                        .get("in2")
                        .is_some_and(|v| v.attribute("type") == Some("float"))
                {
                    let b = self.value("in2", "float", 0.)?;
                    let base = self.c.code.len();
                    for i in 0..4 {
                        if small && i == 3 {
                            self.c.emit(Op::Literal(Vec4::W))?;
                        } else {
                            let slot = self.c.emit(Op::Binary(
                                a + i,
                                b,
                                if kind == "add" {
                                    two(|a, b| a + b, "a + b")
                                } else {
                                    two(|a, b| a - b, "a - b")
                                },
                            ))?;
                            if small {
                                self.c.code[slot].width = 3;
                            }
                        }
                    }
                    return Ok(base);
                }
                let b = self.matrix_input("in2", t, matches!(kind, "multiply" | "divide"))?;
                match kind {
                    "add" => Matrix::Add(a, b),
                    "subtract" => Matrix::Subtract(a, b),
                    "multiply" => Matrix::Multiply(a, b),
                    _ => Matrix::Divide(a, b),
                }
            }
            "switch" | "ifgreater" | "ifgreatereq" | "ifequal" => {
                let op = if kind == "switch" {
                    self.switch(t)?
                } else {
                    self.conditional(kind, t)?
                };
                let base = self.c.code.len();
                for i in 0..4 {
                    let part = match &op {
                        _ if small && i == 3 => Op::Literal(Vec4::W),
                        Op::Select(a, b, x, y, test) => Op::Select(*a, *b, x + i, y + i, *test),
                        Op::Switch(which, slots) => {
                            Op::Switch(*which, Box::new(slots.map(|s| s + i)))
                        }
                        _ => return Err("invalid matrix selector".into()),
                    };
                    self.c.emit(part)?;
                }
                return Ok(base);
            }
            _ => return Err(format!("unsupported matrix node '{}'", label(kind))),
        };
        let base = self.c.emit(Op::Matrix(expr, small))?;
        for _ in 1..4 {
            self.c.emit(Op::Reserved)?;
        }
        Ok(base)
    }

    pub(super) fn matrix_result(&mut self, kind: &str, t: &str) -> Result<Op> {
        let id = if kind == "determinant" { "in" } else { "mat" };
        let fallback = if t == "vector4"
            || self
                .node
                .attribute("nodedef")
                .is_some_and(|name| name.ends_with("M4") || name.ends_with("matrix44"))
        {
            "matrix44"
        } else {
            "matrix33"
        };
        let matrix = self
            .inputs
            .get(id)
            .map(|v| ty(*v))
            .transpose()?
            .unwrap_or(fallback);
        let mat = self.matrix_input(id, matrix, true)?;
        match (kind, t, matrix) {
            ("determinant", "float", _) => Ok(Op::Determinant(mat)),
            ("transformmatrix", "vector2", "matrix33")
            | ("transformmatrix", "vector3", "matrix33" | "matrix44")
            | ("transformmatrix", "vector4", "matrix44") => {
                let axis = match (t, matrix) {
                    ("vector2", _) => Vec4::Z,
                    ("vector3", "matrix44") => Vec4::W,
                    _ => Vec4::ZERO,
                };
                Ok(Op::TransformMatrix(mat, self.value("in", t, 0.)?, axis))
            }
            _ => Err("unsupported vector or matrix dimensions".into()),
        }
    }
}
