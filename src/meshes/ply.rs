//! Одинаковая схема полей для текста и обоих порядков байтов. Списки
//! неизвестного назначения пропускаем без выделения буфера по длине из файла.
use super::*;

pub(super) fn parse(bytes: &[u8], cancelled: &dyn Fn() -> bool) -> Result<Mesh, String> {
    let bytes = strip_bom(bytes);
    let header = parse_ply_header(bytes)?;
    validate_ply_header(&header)?;
    let body = &bytes[header.body_offset..];
    if header.encoding == PlyEncoding::Ascii {
        let mut tokens = std::str::from_utf8(body).map_err(|_| "meshes: invalid ASCII PLY")?.split_whitespace();
        let mesh = read(&header, cancelled, |ty| ply_ascii_scalar(tokens.next().ok_or("meshes: truncated PLY")?, ty))?;
        if tokens.next().is_some() {
            return Err("meshes: trailing PLY values".into());
        }
        Ok(mesh)
    } else {
        let mut pos = 0;
        let little = header.encoding == PlyEncoding::BinaryLittle;
        let mesh = read(&header, cancelled, |ty| ply_binary_scalar(body, &mut pos, ty, little))?;
        if pos != body.len() {
            return Err("meshes: trailing PLY bytes".into());
        }
        Ok(mesh)
    }
}

fn integer(value: PlyScalar) -> Result<usize, String> {
    let PlyScalar::Int(v) = value else {
        return Err("meshes: integer required for PLY index or count".into());
    };
    usize::try_from(v).map_err(|_| "meshes: invalid PLY index or count".into())
}

fn component(value: f64, ty: PlyType) -> f64 {
    if ty.is_float() {
        value
    } else {
        let max = (1u64 << (ty.size() * 8 - usize::from(!ty.is_unsigned()))) - 1;
        value / max as f64
    }
}

fn read(
    header: &PlyHeader,
    cancelled: &dyn Fn() -> bool,
    mut next: impl FnMut(PlyType) -> Result<PlyScalar, String>,
) -> Result<Mesh, String> {
    let vertex = ply_element(header, "vertex").expect("validated PLY header");
    if vertex.count == 0 {
        return Err("meshes: PLY has no vertices".into());
    }
    let normals = ply_name_present(vertex, "nx");
    let uvs = ["s", "u", "texture_u"].iter().any(|n| ply_name_present(vertex, n));
    let mut mesh = Mesh::default();
    let mut face_uvs = Vec::new();
    let mut total = 0;
    for element in &header.elements {
        let is_vertex = element.name == "vertex";
        let is_face = element.name == "face";
        let corner_uv = is_face
            && element
                .properties
                .iter()
                .any(|p| matches!(p,PlyProperty::List{name,..} if matches!(name.as_str(),"texcoord"|"texcoords")));
        for row in 0..element.count {
            if row % 4096 == 0 {
                check(cancelled)?;
            }
            let mut position = [0.; 3];
            let mut normal = [0.; 3];
            let mut uv = [0.; 2];
            let mut color = [1.; 4];
            let mut colored = false;
            let mut corners = Vec::new();
            let start = face_uvs.len();
            for property in &element.properties {
                match property {
                    PlyProperty::Scalar { ty, name } => {
                        let v = next(*ty)?.as_f64();
                        match name.as_str() {
                            "x" => position[0] = v,
                            "y" => position[1] = v,
                            "z" => position[2] = v,
                            "nx" => normal[0] = v,
                            "ny" => normal[1] = v,
                            "nz" => normal[2] = v,
                            "s" | "u" | "texture_u" => uv[0] = v,
                            "t" | "v" | "texture_v" => uv[1] = v,
                            "red" | "green" | "blue" | "alpha" | "r" | "g" | "b" | "a" => {
                                let c = match name.as_bytes()[0] {
                                    b'r' => 0,
                                    b'g' => 1,
                                    b'b' => 2,
                                    _ => 3,
                                };
                                color[c] = component(v, *ty);
                                colored = true;
                            }
                            _ => {}
                        }
                    }
                    PlyProperty::List { count_ty, item_ty, name } => {
                        let count = integer(next(*count_ty)?)?;
                        let indices = is_face
                            && matches!(
                                name.as_str(),
                                "vertex_indices" | "vertex_index" | "vertexindexes" | "vertexindex"
                            );
                        let tex = is_face && matches!(name.as_str(), "texcoord" | "texcoords");
                        if count > 2 * MAX_CORNERS
                            || indices && (count < 3 || count > MAX_CORNERS - total)
                            || tex && (count % 2 != 0 || count / 2 > MAX_CORNERS - face_uvs.len())
                        {
                            return Err("meshes: invalid PLY list length".into());
                        }
                        if indices {
                            total += count;
                        }
                        for j in 0..count {
                            if j % 8192 == 0 && j > 0 {
                                check(cancelled)?;
                            }
                            let value = next(*item_ty)?;
                            if indices {
                                let i = integer(value)?;
                                if i >= vertex.count {
                                    return Err("meshes: invalid PLY face vertex index".into());
                                }
                                corners.push(Corner {
                                    vertex: i,
                                    normal: normals.then_some(i),
                                    uv: if corner_uv { Some(start + j) } else { uvs.then_some(i) },
                                });
                            } else if tex {
                                if j % 2 == 0 {
                                    face_uvs.push([value.as_f64(), 0.]);
                                } else {
                                    face_uvs.last_mut().expect("UV pair")[1] = value.as_f64();
                                }
                            }
                        }
                    }
                }
            }
            if is_vertex {
                mesh.vertices.push(position);
                if normals {
                    mesh.normals.push(normal);
                }
                if uvs {
                    mesh.uvs.push(uv);
                }
                if colored {
                    mesh.colors.push(color);
                }
            } else if is_face {
                if corner_uv && face_uvs.len() - start != corners.len() {
                    return Err("meshes: mismatched PLY corner UV count".into());
                }
                mesh.faces.push(Face { corners });
                if colored {
                    mesh.face_colors.push(color);
                }
            }
        }
    }
    if !face_uvs.is_empty() {
        mesh.uvs = face_uvs;
    }
    mesh.point_cloud = mesh.faces.is_empty();
    Ok(mesh)
}
