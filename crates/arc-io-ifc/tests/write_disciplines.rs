//! IFC writing of the structural, building services and site element kinds, distribution ports
//! and systems, zones, profile sets, classification codes and the site body.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    reason = "test code: fixtures and assertions"
)]

mod support;

use arc_base::math::{Point2, Point3, Vector3};
use arc_io_ifc::write::{
    BarDimensions, Body, Classification, Element, ElementKind, ElementType, FlowDirection, Group,
    GroupKind, OutputSchema, Port, Profile, ProfileShape, Spatial, Storey,
};
use arc_io_ifc::{IfcFile, Parameter, ReadOptions, WriteModel, WriteOptions, codes, read, write};

const STOREY: u128 = 0x100;

/// Every new kind with its IFC entity and one predefined value (none for a mesh).
const KINDS: [(ElementKind, &str, Option<&str>); 32] = [
    (ElementKind::Footing, "IFCFOOTING", Some("PAD_FOOTING")),
    (ElementKind::Pile, "IFCPILE", Some("BORED")),
    (
        ElementKind::ReinforcingBar,
        "IFCREINFORCINGBAR",
        Some("MAIN"),
    ),
    (ElementKind::ReinforcingMesh, "IFCREINFORCINGMESH", None),
    (
        ElementKind::ElementAssembly,
        "IFCELEMENTASSEMBLY",
        Some("TRUSS"),
    ),
    (
        ElementKind::BuildingElementPart,
        "IFCBUILDINGELEMENTPART",
        Some("INSULATION"),
    ),
    (
        ElementKind::DuctSegment,
        "IFCDUCTSEGMENT",
        Some("RIGIDSEGMENT"),
    ),
    (ElementKind::DuctFitting, "IFCDUCTFITTING", Some("BEND")),
    (ElementKind::PipeFitting, "IFCPIPEFITTING", Some("JUNCTION")),
    (ElementKind::AirTerminal, "IFCAIRTERMINAL", Some("DIFFUSER")),
    (ElementKind::Valve, "IFCVALVE", Some("ISOLATING")),
    (ElementKind::Damper, "IFCDAMPER", Some("FIREDAMPER")),
    (
        ElementKind::CableCarrierSegment,
        "IFCCABLECARRIERSEGMENT",
        Some("CABLETRAYSEGMENT"),
    ),
    (
        ElementKind::CableCarrierFitting,
        "IFCCABLECARRIERFITTING",
        Some("TEE"),
    ),
    (
        ElementKind::CableSegment,
        "IFCCABLESEGMENT",
        Some("CABLESEGMENT"),
    ),
    (ElementKind::Outlet, "IFCOUTLET", Some("POWEROUTLET")),
    (
        ElementKind::SwitchingDevice,
        "IFCSWITCHINGDEVICE",
        Some("TOGGLESWITCH"),
    ),
    (ElementKind::Sensor, "IFCSENSOR", Some("SMOKESENSOR")),
    (ElementKind::Alarm, "IFCALARM", Some("SIREN")),
    (
        ElementKind::ElectricDistributionBoard,
        "IFCELECTRICDISTRIBUTIONBOARD",
        Some("SWITCHBOARD"),
    ),
    (
        ElementKind::FireSuppressionTerminal,
        "IFCFIRESUPPRESSIONTERMINAL",
        Some("SPRINKLER"),
    ),
    (ElementKind::Pump, "IFCPUMP", Some("CIRCULATOR")),
    (ElementKind::Boiler, "IFCBOILER", Some("WATER")),
    (
        ElementKind::AudioVisualAppliance,
        "IFCAUDIOVISUALAPPLIANCE",
        Some("AMPLIFIER"),
    ),
    (ElementKind::Coil, "IFCCOIL", Some("DXCOOLINGCOIL")),
    (
        ElementKind::CommunicationsAppliance,
        "IFCCOMMUNICATIONSAPPLIANCE",
        Some("ANTENNA"),
    ),
    (
        ElementKind::DuctSilencer,
        "IFCDUCTSILENCER",
        Some("FLATOVAL"),
    ),
    (ElementKind::Fan, "IFCFAN", Some("CENTRIFUGALAIRFOIL")),
    (ElementKind::Filter, "IFCFILTER", Some("AIRPARTICLEFILTER")),
    (ElementKind::FlowMeter, "IFCFLOWMETER", Some("ENERGYMETER")),
    (
        ElementKind::UnitaryControlElement,
        "IFCUNITARYCONTROLELEMENT",
        Some("ALARMPANEL"),
    ),
    (
        ElementKind::GeographicElement,
        "IFCGEOGRAPHICELEMENT",
        Some("TERRAIN"),
    ),
];

fn square(size: f64) -> Vec<Point2> {
    vec![
        Point2::new(0.0, 0.0),
        Point2::new(size, 0.0),
        Point2::new(size, size),
        Point2::new(0.0, size),
    ]
}

fn cube() -> Body {
    Body::Extrusion {
        outer: square(0.5),
        holes: Vec::new(),
        direction: Vector3::z(),
        depth: 0.5,
    }
}

fn base() -> WriteModel {
    let mut model = WriteModel::new(
        Spatial::new(1, "Project"),
        Spatial::new(2, "Site"),
        Spatial::new(3, "Building"),
    );
    model.storeys.push(Storey::new(STOREY, "Ground", 0.0));
    model
}

fn element(id: u128, kind: ElementKind) -> Element {
    let mut e = Element::new(id, kind, "E", STOREY);
    e.body = Some(cube());
    e
}

/// Writes in the schema with the default self-check, which fails on a nonconforming file where
/// the schema tables are part of the build (IFC4X3 always).
fn written(model: &WriteModel, schema: OutputSchema, name: &str) -> IfcFile {
    let options = WriteOptions {
        schema,
        ..WriteOptions::default()
    };
    let output = write(model, &options).unwrap();
    support::dump(name, &output.bytes);
    read(&output.bytes, &mut ReadOptions::default())
        .unwrap()
        .file
}

fn record<'a>(file: &'a IfcFile, entity: &str) -> &'a [Parameter] {
    let instance = file.instances_of(entity).next().expect(entity);
    &instance.records.first().unwrap().parameters
}

fn every_kind_model() -> WriteModel {
    let mut model = base();
    for (i, (kind, _, predefined)) in (0u128..).zip(KINDS) {
        let mut e = element(0x1000 + i, kind);
        e.predefined_type = predefined.map(str::to_owned);
        e.element_type = Some(0x2000 + i);
        if kind == ElementKind::ReinforcingBar {
            e.bar = Some(BarDimensions::new(0.016, 0.000_201, 3.2));
        }
        model.elements.push(e);
        let mut t = ElementType::new(0x2000 + i, kind, "Type");
        t.predefined_type = predefined.map(str::to_owned);
        model.types.push(t);
    }
    model
}

#[test]
fn every_new_kind_is_written_with_its_type_and_conforms() {
    let model = every_kind_model();
    for (schema, name) in [
        (OutputSchema::Ifc4, "disciplines_ifc4.ifc"),
        (OutputSchema::Ifc4x3, "disciplines_ifc4x3.ifc"),
    ] {
        let file = written(&model, schema, name);
        for (_, entity, predefined) in KINDS {
            assert_eq!(file.instances_of(entity).count(), 1, "{entity}");
            let type_entity = format!("{entity}TYPE");
            assert_eq!(file.instances_of(&type_entity).count(), 1, "{type_entity}");
            if let Some(value) = predefined {
                assert!(
                    record(&file, entity).contains(&Parameter::Enumeration(value.to_owned())),
                    "{entity}"
                );
            }
        }
        assert_eq!(
            record(&file, "IFCREINFORCINGBAR").get(9),
            Some(&Parameter::Real(0.016))
        );
    }
}

#[test]
fn a_truss_aggregates_its_members() {
    let mut model = base();
    model.elements.push(Element::new(
        1000,
        ElementKind::ElementAssembly,
        "Truss",
        STOREY,
    ));
    let mut chord = element(1001, ElementKind::Member);
    chord.host = Some(1000);
    model.elements.push(chord);
    let file = written(&model, OutputSchema::Ifc4x3, "disciplines_truss.ifc");
    assert_eq!(file.instances_of("IFCRELAGGREGATES").count(), 4);
}

fn services_model() -> WriteModel {
    let mut model = base();
    let mut duct = element(1000, ElementKind::DuctSegment);
    let mut outlet = Port::new(5000, "Out", Point3::new(0.5, 0.0, 0.0));
    outlet.flow = FlowDirection::Source;
    outlet.predefined_type = Some("DUCT".into());
    duct.ports.push(outlet);
    let mut terminal = element(1001, ElementKind::AirTerminal);
    let mut inlet = Port::new(5001, "In", Point3::origin());
    inlet.flow = FlowDirection::Sink;
    inlet.predefined_type = Some("DUCT".into());
    terminal.ports.push(inlet);
    terminal.classifications = vec![Classification::new("Uniclass", "Pr_70_65")];
    duct.classifications = terminal.classifications.clone();
    model.elements.extend([duct, terminal]);
    model.elements.push(element(1002, ElementKind::Space));
    model.connections.push((5000, 5001));
    let mut system = Group::new(2000, "Supply", vec![1000, 1001]);
    system.kind = GroupKind::DistributionSystem {
        predefined_type: Some("VENTILATION".into()),
    };
    let mut zone = Group::new(2001, "Flat 1", vec![1002]);
    zone.kind = GroupKind::Zone;
    model.groups.extend([system, zone]);
    model.site.body = Some(cube());
    model
}

#[test]
fn systems_zones_ports_classifications_and_the_site_body_are_written() {
    let model = services_model();
    for schema in [OutputSchema::Ifc4, OutputSchema::Ifc4x3] {
        let file = written(
            &model,
            schema,
            &format!("services_{}.ifc", schema.identifier()),
        );
        for (entity, count) in [
            ("IFCDISTRIBUTIONPORT", 2),
            ("IFCRELNESTS", 2),
            ("IFCRELCONNECTSPORTS", 1),
            ("IFCDISTRIBUTIONSYSTEM", 1),
            ("IFCRELSERVICESBUILDINGS", 1),
            ("IFCZONE", 1),
            ("IFCRELASSIGNSTOGROUP", 2),
            ("IFCCLASSIFICATION", 1),
            ("IFCCLASSIFICATIONREFERENCE", 1),
            ("IFCRELASSOCIATESCLASSIFICATION", 1),
        ] {
            assert_eq!(file.instances_of(entity).count(), count, "{entity}");
        }
        // The site has a representation.
        assert!(matches!(
            record(&file, "IFCSITE").get(6),
            Some(Parameter::Reference(_))
        ));
    }
}

#[test]
fn every_profile_shape_is_a_profile_set_of_its_type() {
    let shapes = [
        (
            "IFCRECTANGLEPROFILEDEF",
            ProfileShape::Rectangle {
                width: 0.3,
                depth: 0.5,
            },
        ),
        (
            "IFCRECTANGLEHOLLOWPROFILEDEF",
            ProfileShape::HollowRectangle {
                width: 0.1,
                depth: 0.1,
                wall: 0.005,
            },
        ),
        ("IFCCIRCLEPROFILEDEF", ProfileShape::Circle { radius: 0.2 }),
        (
            "IFCCIRCLEHOLLOWPROFILEDEF",
            ProfileShape::HollowCircle {
                radius: 0.1,
                wall: 0.004,
            },
        ),
        (
            "IFCISHAPEPROFILEDEF",
            ProfileShape::IShape {
                width: 0.15,
                depth: 0.3,
                web: 0.0071,
                flange: 0.0107,
                fillet: Some(0.015),
            },
        ),
        (
            "IFCARBITRARYCLOSEDPROFILEDEF",
            ProfileShape::Outline(square(0.2)),
        ),
    ];
    let mut model = base();
    for (i, (_, shape)) in (0u128..).zip(shapes.clone()) {
        let mut e = element(1000 + i, ElementKind::Column);
        e.body = None;
        e.element_type = Some(2000 + i);
        model.elements.push(e);
        let mut t = ElementType::new(2000 + i, ElementKind::Column, "Section");
        t.profile = Some(Profile::new("S", "Steel", shape));
        model.types.push(t);
    }
    for schema in [OutputSchema::Ifc4, OutputSchema::Ifc4x3] {
        let file = written(
            &model,
            schema,
            &format!("profiles_{}.ifc", schema.identifier()),
        );
        for (entity, _) in &shapes {
            assert_eq!(file.instances_of(entity).count(), 1, "{entity}");
        }
        assert_eq!(file.instances_of("IFCMATERIALPROFILESET").count(), 6);
        assert_eq!(file.instances_of("IFCMATERIAL").count(), 1);
    }
}

#[test]
fn broken_references_and_sizes_are_refused() {
    let refused = |model: &WriteModel| write(model, &WriteOptions::default()).unwrap_err().code();
    let mut model = services_model();
    model.connections.push((5000, 9999));
    assert_eq!(refused(&model), codes::IFC_WRITE_REFERENCE_INVALID.code);
    let mut model = services_model();
    model.groups[1].members = vec![1000];
    assert_eq!(refused(&model), codes::IFC_WRITE_REFERENCE_INVALID.code);
    let mut model = base();
    let mut t = ElementType::new(2000, ElementKind::Column, "Section");
    t.profile = Some(Profile::new(
        "S",
        "Steel",
        ProfileShape::HollowCircle {
            radius: 0.1,
            wall: 0.2,
        },
    ));
    model.types.push(t);
    assert_eq!(refused(&model), codes::IFC_WRITE_VALUE_INVALID.code);
}
