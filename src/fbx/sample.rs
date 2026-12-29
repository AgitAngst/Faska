/// Текстовый FBX 7.4: две четырёхугольные грани с нормалями и UV в двух углах на
/// вершину (нормали по углам), материал с отсутствующей внешней картой,
/// два узла с одной сеткой, анимационный стек с движением узла.
pub const ASCII_FBX: &str = r#"; FBX 7.4.0 project file
FBXHeaderExtension:  {
	FBXHeaderVersion: 1003
	FBXVersion: 7400
}
GlobalSettings:  {
	Version: 1000
	Properties70:  {
		P: "UpAxis", "int", "Integer", "",1
		P: "UnitScaleFactor", "double", "Number", "",1
	}
}
Definitions:  {
	Version: 100
	Count: 1
	ObjectType: "Geometry" {
		Count: 1
	}
}
Objects:  {
	Geometry: 1000, "Geometry::Quad", "Mesh" {
		Vertices: *12 {
			a: 0,0,0,1,0,0,1,1,0,0,1,0
		}
		PolygonVertexIndex: *8 {
			a: 0,1,2,-4,0,2,3,-2
		}
		Edges: *8 {
			a: 0,1,2,3,4,5,6,7
		}
		GeometryVersion: 124
		LayerElementNormal: 0 {
			Version: 101
			Name: "LayerElementNormal"
			MappingInformationType: "ByPolygonVertex"
			ReferenceInformationType: "IndexToDirect"
			Normals: *24 {
				a: 0,0,1,0,0,1,0,1,0,0,1,0,0,0,1,0,0,1,0,1,0,0,0,1
			}
		}
		LayerElementUV: 0 {
			Version: 101
			Name: "LayerElementUV"
			MappingInformationType: "ByPolygonVertex"
			ReferenceInformationType: "IndexToDirect"
			UV: *6 {
				a: 0,0,1,0,0,1
			}
			UVIndex: *8 {
				a: 0,1,2,0,2,1,1,2
			}
		}
		Layer: 0 {
			Version: 100
			LayerElement:  {
				Type: "LayerElementNormal"
				TypedIndex: 0
			}
			LayerElement:  {
				Type: "LayerElementUV"
				TypedIndex: 0
			}
		}
	}
	Material: 2000, "Material::MatA", "" {
		Version: 102
		ShadingModel: "phong"
		Properties70:  {
			P: "DiffuseColor", "ColorRGB", "AColorRGB", "",0.25,0.5,0.75
			P: "TransparencyFactor", "double", "Number", "",0
		}
	}
	Texture: 4000, "Texture::MissingTex", "" {
		Type: "TextureVideoClip"
		Version: 202
		TextureName: "Texture::MissingTex"
		Properties70:  {
			P: "FileName", "KString", "AString", "", "textures\missing.png"
		}
		Media: "Video"
		FileName: "textures\missing.png"
		RelativeFilename: "textures\missing.png"
	}
	Model: 3000, "Model::RootNode", "Null" {
		Version: 232
		Properties70:  {
			P: "Lcl Translation", "LVector3", "AVector3", "",0,0,0
		}
		Shading: Y
	}
	Model: 3001, "Model::MeshNodeA", "Mesh" {
		Version: 232
		Properties70:  {
			P: "Lcl Translation", "LVector3", "AVector3", "",2,0,0
		}
		Shading: Y
	}
	Model: 3002, "Model::MeshNodeB", "Mesh" {
		Version: 232
		Properties70:  {
			P: "Lcl Translation", "LVector3", "AVector3", "",5,0,0
		}
		Shading: Y
	}
	Model: 3003, "Model::BoneA", "LimbNode" {
		Version: 232
		Properties70:  {
			P: "Lcl Translation", "LVector3", "AVector3", "",0,0,0
		}
		Shading: Y
	}
	Deformer: 9000, "Deformer::Skin", "Skin" {
		Version: 100
	}
	Deformer: 9001, "Deformer::ClusterA", "Cluster" {
		Version: 100
		Indexes: *2 {
			a: 0,1
		}
		Weights: *2 {
			a: 0.25,0.75
		}
		Transform: *16 {
			a: 1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1
		}
		TransformLink: *16 {
			a: 1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1
		}
	}
	Deformer: 9100, "Deformer::Blend", "BlendShape" {
		Version: 100
	}
	Deformer: 9101, "Deformer::Channel", "BlendShapeChannel" {
		Version: 100
		FullWeights: *1 {
			a: 100
		}
		Properties70:  {
			P: "DeformPercent", "Number", "", "A",50
		}
	}
	Geometry: 9102, "Geometry::Smile", "Shape" {
		Version: 100
		Indexes: *1 {
			a: 1
		}
		Vertices: *3 {
			a: 1,0.5,0
		}
	}
	Model: 3100, "Model::LodGroup", "Null" {
		Version: 232
	}
	NodeAttribute: 3200, "NodeAttribute::LodGroup", "LodGroup" {
		Version: 100
		Properties70:  {
			P: "RelativeDistances", "bool", "", "A",0
		}
	}
	AnimationStack: 5000, "AnimStack::Walk", "" {
		Properties70:  {
			P: "LocalStart", "KTime", "CTime", "",0
			P: "LocalStop", "KTime", "CTime", "",46186158000
		}
	}
	AnimationLayer: 6000, "AnimLayer::Base", "" {
	}
	AnimationCurveNode: 7000, "AnimCurveNode::T", "" {
		Properties70:  {
			P: "X", "Number", "", "A",0
			P: "Y", "Number", "", "A",0
			P: "Z", "Number", "", "A",0
		}
	}
	AnimationCurve: 8000, "AnimCurve::X", "" {
		KeyVerifiable: 0
		Default: 0
		KeyTime: *2 {
			a: 0,46186158000
		}
		KeyValueFloat: *2 {
			a: 0,3
		}
		KeyAttrFlags: *1 {
			a: 24832
		}
		KeyAttrDataFloat: *4 {
			a: 0,0,0,0
		}
		KeyAttrRefCount: *1 {
			a: 2
		}
	}
	AnimationCurve: 8001, "AnimCurve::Y", "" {
		KeyVerifiable: 0
		Default: 0
		KeyTime: *2 {
			a: 0,46186158000
		}
		KeyValueFloat: *2 {
			a: 0,0
		}
		KeyAttrFlags: *1 {
			a: 24832
		}
		KeyAttrDataFloat: *4 {
			a: 0,0,0,0
		}
		KeyAttrRefCount: *1 {
			a: 2
		}
	}
	AnimationCurve: 8002, "AnimCurve::Z", "" {
		KeyVerifiable: 0
		Default: 0
		KeyTime: *2 {
			a: 0,46186158000
		}
		KeyValueFloat: *2 {
			a: 0,0
		}
		KeyAttrFlags: *1 {
			a: 24832
		}
		KeyAttrDataFloat: *4 {
			a: 0,0,0,0
		}
		KeyAttrRefCount: *1 {
			a: 2
		}
	}
}
Connections:  {
	C: "OO",3000,0
	C: "OO",1000,3001
	C: "OO",1000,3002
	C: "OO",3001,3100
	C: "OO",3002,3100
	C: "OO",2000,1000
	C: "OP",4000,2000, "DiffuseColor"
	C: "OO",6000,5000
	C: "OO",7000,6000
	C: "OP",8000,7000, "X"
	C: "OP",8001,7000, "Y"
	C: "OP",8002,7000, "Z"
	C: "OP",7000,3001, "Lcl Translation"
	C: "OO",9000,1000
	C: "OO",9001,9000
	C: "OO",3003,9001
	C: "OO",3003,3000
	C: "OO",3200,3100
	C: "OO",3100,3000
	C: "OO",9100,1000
	C: "OO",9101,9100
	C: "OO",9102,9101
}
"#;

/// Красная пластина смещается на 0,75 по X за одну секунду.
/// В каждом варианте у кривой ровно одна цель: узел, кость или вес морфа.
pub fn animated(kind: &str) -> String {
    fn section(from: &str, until: &str) -> &'static str {
        let start = ASCII_FBX.find(from).unwrap();
        let tail = &ASCII_FBX[start..];
        &tail[..tail.find(until).unwrap()]
    }
    let mut s = section("; FBX", "\t\tPolygonVertexIndex:").to_owned();
    s.push_str("\t\tPolygonVertexIndex: *4 {\n\t\t\ta: 0,1,2,-4\n\t\t}\n\t}\n");
    s.push_str(section("\tMaterial: 2000", "\tTexture: 4000"));
    s.push_str(section("\tModel: 3000", "\tModel: 3002"));
    match kind {
        "node" => {}
        "skin" => s.push_str(
            &section("\tModel: 3003", "\tDeformer: 9100")
                .replace("Indexes: *2 {\n\t\t\ta: 0,1", "Indexes: *4 {\n\t\t\ta: 0,1,2,3")
                .replace("Weights: *2 {\n\t\t\ta: 0.25,0.75", "Weights: *4 {\n\t\t\ta: 1,1,1,1"),
        ),
        "morph" => s.push_str(
            &section("\tDeformer: 9100", "\tModel: 3100")
                .replace("Indexes: *1 {\n\t\t\ta: 1", "Indexes: *4 {\n\t\t\ta: 0,1,2,3")
                .replace(
                    "Vertices: *3 {\n\t\t\ta: 1,0.5,0",
                    "Vertices: *12 {\n\t\t\ta: 0.75,0,0,0.75,0,0,0.75,0,0,0.75,0,0",
                )
                .replace("\"A\",50", "\"A\",0"),
        ),
        _ => unreachable!(),
    }
    s.push_str(section("\tAnimationStack:", "\tAnimationCurveNode:"));
    if kind == "morph" {
        s.push_str("\tAnimationCurveNode: 7000, \"AnimCurveNode::DeformPercent\", \"\" {\n\t\tProperties70: {\n\t\t\tP: \"d|DeformPercent\", \"Number\", \"\", \"A\",0\n\t\t}\n\t}\n");
        s.push_str(&section("\tAnimationCurve: 8000", "\tAnimationCurve: 8001").replace("a: 0,3\n", "a: 0,100\n"));
    } else {
        s.push_str(&section("\tAnimationCurveNode:", "\n}\nConnections:").replace("a: 0,3\n", "a: 0,0.75\n"));
        s.push('\n');
        for axis in ["X", "Y", "Z"] {
            s = s.replace(&format!("P: \"{axis}\""), &format!("P: \"d|{axis}\""));
        }
    }
    s = s
        .replace("0.25,0.5,0.75", "1.0,0.1,0.05")
        .replace("a: 24832", "a: 24836")
        .replace("KeyVerifiable: 0", "KeyVer: 4008")
        .replace("\"LVector3\", \"AVector3\", \"\",", "\"Lcl Translation\", \"\", \"A\",")
        .replace("\"A\",2,0,0", "\"A\",0,0,0");
    s.push_str(
        r#"}
Connections: {
    C: "OO",3000,0
    C: "OO",1000,3001
    C: "OO",3001,3000
    C: "OO",2000,3001
    C: "OO",6000,5000
    C: "OO",7000,6000
"#,
    );
    if kind == "skin" {
        s.push_str(section("\tC: \"OO\",9000,1000", "\tC: \"OO\",3200,3100"));
    }
    if kind == "morph" {
        s.push_str(
            r#"    C: "OO",9100,1000
    C: "OO",9101,9100
    C: "OO",9102,9101
    C: "OP",8000,7000, "d|DeformPercent"
    C: "OP",7000,9101, "DeformPercent"
"#,
        );
    } else {
        for (id, axis) in ["X", "Y", "Z"].into_iter().enumerate() {
            s.push_str(&format!("    C: \"OP\",{},7000, \"d|{axis}\"\n", 8000 + id));
        }
        let target = if kind == "skin" { 3003 } else { 3001 };
        s.push_str(&format!("    C: \"OP\",7000,{target}, \"Lcl Translation\"\n"));
    }
    s.push_str("}\n");
    s
}

pub fn binary(source: &str) -> Vec<u8> {
    // Записываем те же вымышленные данные в формате FBX 7400.
    // Встроенные массивы без сжатия, в именах объектов обратный порядок.
    let mut data = b"Kaydara FBX Binary  \0\x1a\0".to_vec();
    data.extend(7400u32.to_le_bytes());
    let mut lines = source.lines().skip(1).map(str::trim).filter(|line| !line.is_empty());
    let mut open = Vec::new();
    fn finish(data: &mut [u8], start: usize) {
        let len = data.len() as u32;
        data[start..start + 4].copy_from_slice(&len.to_le_bytes());
    }
    while let Some(line) = lines.next() {
        if line == "}" {
            data.extend([0; 13]);
            finish(&mut data, open.pop().unwrap());
            continue;
        }
        let (name, content) = line.split_once(':').unwrap();
        let props = content.trim_end_matches('{').trim();
        let start = data.len();
        data.extend([0; 12]);
        data.push(name.len() as u8);
        data.extend(name.as_bytes());
        let values = data.len();
        let mut count = 0u32;
        if let Some(length) = props.strip_prefix('*') {
            let n = length.parse::<u32>().unwrap();
            let tag = match name {
                "Edges" | "Indexes" | "PolygonVertexIndex" | "UVIndex" | "KeyAttrFlags" | "KeyAttrRefCount" => b'i',
                "KeyTime" => b'l',
                "KeyValueFloat" | "KeyAttrDataFloat" => b'f',
                _ => b'd',
            };
            data.push(tag);
            data.extend(n.to_le_bytes());
            data.extend([0; 4]);
            data.extend((n * if matches!(tag, b'i' | b'f') { 4 } else { 8 }).to_le_bytes());
            for value in lines.next().unwrap().strip_prefix("a: ").unwrap().split(',') {
                match tag {
                    b'i' => data.extend(value.parse::<i32>().unwrap().to_le_bytes()),
                    b'l' => data.extend(value.parse::<i64>().unwrap().to_le_bytes()),
                    b'f' => data.extend(value.parse::<f32>().unwrap().to_le_bytes()),
                    _ => data.extend(value.parse::<f64>().unwrap().to_le_bytes()),
                }
            }
            count = 1;
            assert_eq!(lines.next(), Some("}"));
            finish(&mut data, start);
        } else {
            for token in props.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                count += 1;
                if token.starts_with('"') {
                    let text = token.trim_matches('"');
                    let text = text
                        .split_once("::")
                        .map_or_else(|| text.to_owned(), |(kind, label)| format!("{label}\0\u{1}{kind}"));
                    data.push(b'S');
                    data.extend((text.len() as u32).to_le_bytes());
                    data.extend(text.as_bytes());
                } else if token == "Y" {
                    data.extend([b'C', 1]);
                } else if token.contains('.')
                    || name == "Default"
                    || name == "P"
                        && ["\"Lcl Translation\"", "\"Number\"", "\"double\"", "\"ColorRGB\""]
                            .iter()
                            .any(|s| props.contains(s))
                {
                    data.push(b'D');
                    data.extend(token.parse::<f64>().unwrap().to_le_bytes());
                } else if name == "C"
                    || props.contains("\"KTime\"")
                    || count == 1
                        && matches!(
                            name,
                            "Model"
                                | "Geometry"
                                | "Material"
                                | "Deformer"
                                | "Texture"
                                | "AnimationStack"
                                | "AnimationLayer"
                                | "AnimationCurve"
                                | "AnimationCurveNode"
                                | "NodeAttribute"
                        )
                {
                    data.push(b'L');
                    data.extend(token.parse::<i64>().unwrap().to_le_bytes());
                } else {
                    data.push(b'I');
                    data.extend(token.parse::<i32>().unwrap().to_le_bytes());
                }
            }
            if line.ends_with('{') {
                open.push(start);
            } else {
                finish(&mut data, start);
            }
        }
        let len = (data.len() - values) as u32;
        data[start + 4..start + 8].copy_from_slice(&count.to_le_bytes());
        data[start + 8..start + 12].copy_from_slice(&len.to_le_bytes());
    }
    assert!(open.is_empty());
    data.extend([0; 13]);
    data
}
