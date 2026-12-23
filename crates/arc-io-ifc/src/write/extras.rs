//! Cross sections, distribution ports and systems, zones, classification codes and the attributes
//! only some element kinds have.

use std::collections::{BTreeMap, BTreeSet};

use arc_base::Result;
use arc_base::math::{Point2, Point3};

use crate::error::reasons;
use crate::loss::Source;
use crate::model::Parameter;

use super::{
    Context, Element, ElementKind, Group, Placement, Target, WriteModel, Writer, bad_reference,
    choice, derived_id, enumeration, global_id, invalid, label, reals, reference, references, role,
};

/// The direction of flow through a port (`IfcFlowDirectionEnum`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FlowDirection {
    /// `SOURCE`: the medium leaves the element.
    Source,
    /// `SINK`: the medium enters the element.
    Sink,
    /// `SOURCEANDSINK`.
    SourceAndSink,
    /// `NOTDEFINED`.
    #[default]
    NotDefined,
}

/// A distribution port (`IfcDistributionPort`) of an element.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Port {
    /// The identifier its `GlobalId` is made from; connections name it.
    pub id: u128,
    /// The name.
    pub name: String,
    /// The direction of flow.
    pub flow: FlowDirection,
    /// The `PredefinedType`: `DUCT`, `PIPE`, `CABLE`, `CABLECARRIER` or a text of the caller.
    pub predefined_type: Option<String>,
    /// The position in the element's placement, in the length unit.
    pub position: Point3,
}

impl Port {
    /// A port at `position` of the element's placement.
    #[must_use]
    pub fn new(id: u128, name: &str, position: Point3) -> Self {
        Self {
            id,
            name: name.to_owned(),
            flow: FlowDirection::NotDefined,
            predefined_type: None,
            position,
        }
    }
}

/// A code of a classification system.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Classification {
    /// The name of the system (`IfcClassification`), not empty.
    pub system: String,
    /// The code (`IfcClassificationReference.Identification`), not empty.
    pub code: String,
    /// The title of the code; `None` omits it.
    pub name: Option<String>,
}

impl Classification {
    /// The code `code` of the system `system`.
    #[must_use]
    pub fn new(system: &str, code: &str) -> Self {
        Self {
            system: system.to_owned(),
            code: code.to_owned(),
            name: None,
        }
    }
}

/// The dimensions of a reinforcing bar, in the length unit (the area squared).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct BarDimensions {
    /// `NominalDiameter`, positive.
    pub nominal_diameter: f64,
    /// `CrossSectionArea`, positive.
    pub cross_section_area: f64,
    /// `BarLength`, positive.
    pub length: f64,
}

impl BarDimensions {
    /// The dimensions of a bar.
    #[must_use]
    pub fn new(nominal_diameter: f64, cross_section_area: f64, length: f64) -> Self {
        Self {
            nominal_diameter,
            cross_section_area,
            length,
        }
    }
}

/// The outline of a cross section, centered on the origin of its plane, in the length unit.
#[derive(Debug, Clone, PartialEq)]
pub enum ProfileShape {
    /// `IfcRectangleProfileDef`.
    Rectangle {
        /// The extent along x.
        width: f64,
        /// The extent along y.
        depth: f64,
    },
    /// `IfcRectangleHollowProfileDef`.
    HollowRectangle {
        /// The extent along x.
        width: f64,
        /// The extent along y.
        depth: f64,
        /// The wall thickness.
        wall: f64,
    },
    /// `IfcCircleProfileDef`.
    Circle {
        /// The radius.
        radius: f64,
    },
    /// `IfcCircleHollowProfileDef`.
    HollowCircle {
        /// The outer radius.
        radius: f64,
        /// The wall thickness.
        wall: f64,
    },
    /// `IfcIShapeProfileDef`.
    IShape {
        /// The flange width.
        width: f64,
        /// The overall depth.
        depth: f64,
        /// The web thickness.
        web: f64,
        /// The flange thickness.
        flange: f64,
        /// The fillet radius between web and flange.
        fillet: Option<f64>,
    },
    /// Any other closed outline (`IfcArbitraryClosedProfileDef`).
    Outline(Vec<Point2>),
}

/// A named cross section of one material.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Profile {
    /// The name of the section, such as a standard designation.
    pub name: String,
    /// The material.
    pub material: String,
    /// The outline.
    pub shape: ProfileShape,
}

impl Profile {
    /// The section `name` of `material`.
    #[must_use]
    pub fn new(name: &str, material: &str, shape: ProfileShape) -> Self {
        Self {
            name: name.to_owned(),
            material: material.to_owned(),
            shape,
        }
    }
}

/// What a [`Group`] is.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum GroupKind {
    /// `IfcGroup`.
    #[default]
    Group,
    /// `IfcZone`, whose members are spaces.
    Zone,
    /// `IfcDistributionSystem`, which serves the building (`IfcRelServicesBuildings`).
    DistributionSystem {
        /// The `PredefinedType` from `IfcDistributionSystemEnum`, for example `VENTILATION`,
        /// `DOMESTICCOLDWATER`, `DRAINAGE` or `ELECTRICAL`; another text is `USERDEFINED`.
        predefined_type: Option<String>,
    },
}

/// The values of `IfcDistributionSystemEnum`.
const SYSTEMS: &[&str] = &[
    "AIRCONDITIONING",
    "AUDIOVISUAL",
    "CHEMICAL",
    "CHILLEDWATER",
    "COMMUNICATION",
    "COMPRESSEDAIR",
    "CONDENSERWATER",
    "CONTROL",
    "CONVEYING",
    "DATA",
    "DISPOSAL",
    "DOMESTICCOLDWATER",
    "DOMESTICHOTWATER",
    "DRAINAGE",
    "EARTHING",
    "ELECTRICAL",
    "ELECTROACOUSTIC",
    "EXHAUST",
    "FIREPROTECTION",
    "FUEL",
    "GAS",
    "HAZARDOUS",
    "HEATING",
    "LIGHTING",
    "LIGHTNINGPROTECTION",
    "MUNICIPALSOLIDWASTE",
    "OIL",
    "OPERATIONAL",
    "POWERGENERATION",
    "RAINWATER",
    "REFRIGERATION",
    "SECURITY",
    "SEWAGE",
    "SIGNAL",
    "STORMWATER",
    "TELEPHONE",
    "TV",
    "VACUUM",
    "VENT",
    "VENTILATION",
    "WASTEWATER",
    "WATERSUPPLY",
];

/// The attributes after `Tag` of an occurrence that is not a space, door, window or flight.
pub(super) fn kind_attributes(
    element: &Element,
    predefined: Parameter,
    parameters: &mut Vec<Parameter>,
) -> Result<()> {
    let omitted = |count| std::iter::repeat_n(Parameter::Omitted, count);
    match element.kind {
        // `PredefinedType`, `ConstructionType`.
        ElementKind::Pile => parameters.extend([predefined, Parameter::Omitted]),
        // `AssemblyPlace`, `PredefinedType`.
        ElementKind::ElementAssembly => parameters.extend([Parameter::Omitted, predefined]),
        // `SteelGrade`, the three dimensions, `PredefinedType`, `BarSurface`.
        ElementKind::ReinforcingBar => {
            parameters.push(Parameter::Omitted);
            match element.bar {
                Some(bar) => {
                    for value in [bar.nominal_diameter, bar.cross_section_area, bar.length] {
                        if !(value.is_finite() && value > 0.0) {
                            return Err(invalid("bar dimensions"));
                        }
                        parameters.push(Parameter::Real(value));
                    }
                }
                None => parameters.extend(omitted(3)),
            }
            parameters.extend([predefined, Parameter::Omitted]);
        }
        // `SteelGrade` and the eight mesh dimensions, `PredefinedType`.
        ElementKind::ReinforcingMesh => {
            parameters.extend(omitted(9));
            parameters.push(predefined);
        }
        _ => parameters.push(predefined),
    }
    Ok(())
}

/// The attributes an element type of `kind` has after its `PredefinedType`, all omitted.
pub(super) fn trailing_type_attributes(kind: ElementKind) -> usize {
    match kind {
        // The dimensions, surface and bending shape of a bar type.
        ElementKind::ReinforcingBar => 6,
        // The dimensions and bending shape of a mesh type.
        ElementKind::ReinforcingMesh => 10,
        _ => 0,
    }
}

/// The entity of a group, with its attributes after `ObjectType` added to `parameters`.
pub(super) fn group_record(kind: &GroupKind, parameters: &mut Vec<Parameter>) -> &'static str {
    match kind {
        GroupKind::Group => "IFCGROUP",
        GroupKind::Zone => {
            parameters.push(Parameter::Omitted);
            "IFCZONE"
        }
        GroupKind::DistributionSystem { predefined_type } => {
            let (predefined, user_type) = choice(predefined_type.as_deref(), SYSTEMS);
            if let (Some(user_type), Some(object_type)) = (user_type, parameters.get_mut(4)) {
                *object_type = user_type;
            }
            parameters.extend([Parameter::Omitted, predefined]);
            "IFCDISTRIBUTIONSYSTEM"
        }
    }
}

/// Checks zones, port identifiers, connections, classification codes and profiles.
pub(super) fn check(model: &WriteModel, kinds: &BTreeMap<u128, ElementKind>) -> Result<()> {
    for group in model.groups.iter().filter(|g| g.kind == GroupKind::Zone) {
        if let Some(&member) = group
            .members
            .iter()
            .find(|m| kinds.get(m) != Some(&ElementKind::Space))
        {
            return Err(bad_reference(member));
        }
    }
    let mut ports = BTreeSet::new();
    for element in &model.elements {
        for port in &element.ports {
            if !ports.insert(port.id) {
                return Err(bad_reference(port.id));
            }
        }
        for c in &element.classifications {
            if c.system.is_empty() || c.code.is_empty() {
                return Err(invalid("classification"));
            }
        }
    }
    let mut connected = BTreeSet::new();
    for &(a, b) in &model.connections {
        for port in [a, b] {
            if !ports.contains(&port) || !connected.insert(port) {
                return Err(bad_reference(port));
            }
        }
    }
    if model
        .types
        .iter()
        .any(|t| t.profile.is_some() && !t.layers.is_empty())
    {
        return Err(invalid("profile with layers"));
    }
    Ok(())
}

impl Writer<'_> {
    /// The ports of a written element, placed in its placement and nested in it.
    pub(super) fn ports(
        &mut self,
        element: &Element,
        placement: u64,
        instance: u64,
        context: &mut Context,
    ) -> Result<()> {
        if element.ports.is_empty() {
            return Ok(());
        }
        if !self.target.supports("IFCDISTRIBUTIONPORT") {
            Target::unrepresentable(&mut self.loss, "IFCDISTRIBUTIONPORT", None);
            return Ok(());
        }
        let mut written = Vec::with_capacity(element.ports.len());
        for port in &element.ports {
            let id = self.global_id(port.id)?;
            let axes = self.axes(&Placement {
                origin: port.position,
                ..Placement::default()
            })?;
            let own = self.local_placement(Some(placement), axes)?;
            let flow = match port.flow {
                FlowDirection::Source => "SOURCE",
                FlowDirection::Sink => "SINK",
                FlowDirection::SourceAndSink => "SOURCEANDSINK",
                FlowDirection::NotDefined => "NOTDEFINED",
            };
            let (predefined, user_type) = choice(
                port.predefined_type.as_deref(),
                &["CABLE", "CABLECARRIER", "DUCT", "PIPE"],
            );
            let record = self.add(
                "IFCDISTRIBUTIONPORT",
                &[
                    id,
                    Parameter::Omitted,
                    label(&port.name),
                    Parameter::Omitted,
                    user_type.unwrap_or(Parameter::Omitted),
                    reference(own),
                    Parameter::Omitted,
                    enumeration(flow),
                    predefined,
                    Parameter::Omitted,
                ],
            )?;
            context.ports.insert(port.id, record);
            written.push(record);
        }
        self.relationship(
            "IFCRELNESTS",
            derived_id(element.id, role::NESTS, 0),
            reference(instance),
            references(&written),
        )
    }

    /// The `IfcRelConnectsPorts` of the connected ports; a pair with a port of an element that was
    /// not written is reported.
    pub(super) fn connections(&mut self, model: &WriteModel, context: &Context) -> Result<()> {
        for &(a, b) in &model.connections {
            let (Some(&from), Some(&to)) = (context.ports.get(&a), context.ports.get(&b)) else {
                self.loss
                    .add(reasons::NOT_WRITTEN, "IFCRELCONNECTSPORTS", None, 1);
                continue;
            };
            let id = self.global_id(derived_id(a, role::CONNECTS, 0))?;
            self.add(
                "IFCRELCONNECTSPORTS",
                &[
                    id,
                    Parameter::Omitted,
                    Parameter::Omitted,
                    Parameter::Omitted,
                    reference(from),
                    reference(to),
                    Parameter::Omitted,
                ],
            )?;
        }
        Ok(())
    }

    /// The `IfcRelServicesBuildings` of a distribution system.
    pub(super) fn services(
        &mut self,
        group: &Group,
        instance: u64,
        context: &Context,
    ) -> Result<()> {
        if !matches!(group.kind, GroupKind::DistributionSystem { .. }) {
            return Ok(());
        }
        self.relationship(
            "IFCRELSERVICESBUILDINGS",
            derived_id(group.id, role::SERVICES, 0),
            reference(instance),
            references(&[context.building]),
        )
    }

    /// One `IfcClassification` per system, one `IfcClassificationReference` per code and the
    /// association of its elements.
    pub(super) fn classifications(&mut self, model: &WriteModel, context: &Context) -> Result<()> {
        // (system, code) -> the title, the identifier of the association and the elements.
        type Code<'a> = (Option<&'a str>, u128, Vec<u64>);
        let mut codes: BTreeMap<(&str, &str), Code<'_>> = BTreeMap::new();
        for element in &model.elements {
            let Some(&instance) = context.elements.get(&element.id) else {
                continue;
            };
            for (index, c) in (0u32..).zip(&element.classifications) {
                let entry = codes.entry((&c.system, &c.code)).or_insert_with(|| {
                    (
                        c.name.as_deref(),
                        derived_id(element.id, role::CLASSIFICATION, index),
                        Vec::new(),
                    )
                });
                if entry.2.last() != Some(&instance) {
                    entry.2.push(instance);
                }
            }
        }
        let mut systems: BTreeMap<&str, u64> = BTreeMap::new();
        for ((system, code), (name, id, elements)) in codes {
            let source = match systems.get(system) {
                Some(&source) => source,
                None => {
                    let source = self.add(
                        "IFCCLASSIFICATION",
                        &[
                            Parameter::Omitted,
                            Parameter::Omitted,
                            Parameter::Omitted,
                            label(system),
                            Parameter::Omitted,
                            Parameter::Omitted,
                            Parameter::Omitted,
                        ],
                    )?;
                    systems.insert(system, source);
                    source
                }
            };
            let item = self.add(
                "IFCCLASSIFICATIONREFERENCE",
                &[
                    Parameter::Omitted,
                    label(code),
                    name.map_or(Parameter::Omitted, label),
                    reference(source),
                    Parameter::Omitted,
                    Parameter::Omitted,
                ],
            )?;
            self.relationship(
                "IFCRELASSOCIATESCLASSIFICATION",
                id,
                references(&elements),
                reference(item),
            )?;
        }
        Ok(())
    }

    /// The `IfcMaterialProfileSet` of each type with a cross section, associated with the type.
    pub(super) fn profile_sets<'a>(
        &mut self,
        model: &'a WriteModel,
        context: &Context,
        materials: &mut BTreeMap<&'a str, u64>,
    ) -> Result<()> {
        for element_type in &model.types {
            let Some(profile) = &element_type.profile else {
                continue;
            };
            let Some(&instance) = context.types.get(&element_type.id) else {
                continue;
            };
            if !self.target.supports("IFCMATERIALPROFILESET") {
                Target::unrepresentable(
                    &mut self.loss,
                    "IFCMATERIALPROFILESET",
                    Some(&global_id(element_type.id)),
                );
                continue;
            }
            let Some(section) = self.profile(profile)? else {
                self.loss.add(
                    reasons::NOT_WRITTEN,
                    "IFCMATERIALPROFILESET",
                    Some(Source::Text(&global_id(element_type.id))),
                    1,
                );
                continue;
            };
            let material = match materials.get(profile.material.as_str()) {
                Some(&material) => material,
                None => {
                    let material = self.add(
                        "IFCMATERIAL",
                        &[
                            label(&profile.material),
                            Parameter::Omitted,
                            Parameter::Omitted,
                        ],
                    )?;
                    materials.insert(&profile.material, material);
                    material
                }
            };
            let entry = self.add(
                "IFCMATERIALPROFILE",
                &[
                    label(&profile.name),
                    Parameter::Omitted,
                    reference(material),
                    reference(section),
                    Parameter::Omitted,
                    Parameter::Omitted,
                ],
            )?;
            let set = self.add(
                "IFCMATERIALPROFILESET",
                &[
                    label(&profile.name),
                    Parameter::Omitted,
                    references(&[entry]),
                    Parameter::Omitted,
                ],
            )?;
            self.relationship(
                "IFCRELASSOCIATESMATERIAL",
                derived_id(element_type.id, role::MATERIAL, 0),
                references(&[instance]),
                reference(set),
            )?;
        }
        Ok(())
    }

    /// The profile definition of a section; `None` when its outline has no area. A size that is
    /// not positive or a wall that leaves no hole is an error.
    fn profile(&mut self, profile: &super::Profile) -> Result<Option<u64>> {
        let positive = |values: &[f64]| {
            if values.iter().all(|v| v.is_finite() && *v > 0.0) {
                Ok(())
            } else {
                Err(invalid("profile"))
            }
        };
        let (entity, values): (&str, Vec<Option<f64>>) = match profile.shape {
            ProfileShape::Rectangle { width, depth } => {
                positive(&[width, depth])?;
                ("IFCRECTANGLEPROFILEDEF", vec![Some(width), Some(depth)])
            }
            ProfileShape::HollowRectangle { width, depth, wall } => {
                positive(&[width, depth, wall, width.min(depth) - 2.0 * wall])?;
                (
                    "IFCRECTANGLEHOLLOWPROFILEDEF",
                    vec![Some(width), Some(depth), Some(wall), None, None],
                )
            }
            ProfileShape::Circle { radius } => {
                positive(&[radius])?;
                ("IFCCIRCLEPROFILEDEF", vec![Some(radius)])
            }
            ProfileShape::HollowCircle { radius, wall } => {
                positive(&[radius, wall, radius - wall])?;
                ("IFCCIRCLEHOLLOWPROFILEDEF", vec![Some(radius), Some(wall)])
            }
            ProfileShape::IShape {
                width,
                depth,
                web,
                flange,
                fillet,
            } => {
                positive(&[width, depth, web, flange, width - web, depth - 2.0 * flange])?;
                if let Some(fillet) = fillet {
                    positive(&[fillet])?;
                }
                (
                    "IFCISHAPEPROFILEDEF",
                    vec![
                        Some(width),
                        Some(depth),
                        Some(web),
                        Some(flange),
                        fillet,
                        None,
                        None,
                    ],
                )
            }
            ProfileShape::Outline(ref points) => {
                if !points.iter().all(|p| p.x.is_finite() && p.y.is_finite()) {
                    return Err(invalid("profile"));
                }
                if self.thin(points) {
                    return Ok(None);
                }
                let curve = self.polyline(points)?;
                return self
                    .add(
                        "IFCARBITRARYCLOSEDPROFILEDEF",
                        &[enumeration("AREA"), label(&profile.name), reference(curve)],
                    )
                    .map(Some);
            }
        };
        let origin = self.add("IFCCARTESIANPOINT", &[reals(&[0.0, 0.0])])?;
        let position = self.add(
            "IFCAXIS2PLACEMENT2D",
            &[reference(origin), Parameter::Omitted],
        )?;
        let mut parameters = vec![
            enumeration("AREA"),
            label(&profile.name),
            reference(position),
        ];
        parameters.extend(
            values
                .into_iter()
                .map(|v| v.map_or(Parameter::Omitted, Parameter::Real)),
        );
        self.add(entity, &parameters).map(Some)
    }
}
