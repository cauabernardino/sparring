use super::*;

#[test]
fn fix44_resolves_message_field_and_enum_names() {
    let fix44 = Dictionary::builtin(FixVersion::Fix44).unwrap();

    assert_eq!(fix44.message("NewOrderSingle").unwrap().msg_type, "D");
    let side = fix44.field("Side").unwrap();
    assert_eq!(side.tag, 54);
    assert_eq!(side.resolve("Buy"), Some("1"));
    assert_eq!(side.resolve("SELL_SHORT"), Some("5"));
    assert_eq!(side.resolve("SellShort"), Some("5"));
    assert_eq!(side.resolve("2"), Some("2"));
    assert_eq!(side.resolve("Sideways"), None);
    assert_eq!(side.describe("1"), Some("BUY"));
}

#[test]
fn every_builtin_loads() {
    for version in [FixVersion::Fix42, FixVersion::Fix44, FixVersion::Fix50Sp2] {
        let dictionary =
            Dictionary::builtin(version).unwrap_or_else(|err| panic!("{version:?}: {err:?}"));
        assert!(
            dictionary.message("Logon").is_some(),
            "{version:?} has Logon"
        );
        assert_eq!(
            dictionary.header.first(),
            Some(&Member::Field(8)),
            "{version:?} header starts with BeginString"
        );
    }
}

#[test]
fn fix50sp2_takes_session_layer_from_fixt11() {
    let fix50 = Dictionary::builtin(FixVersion::Fix50Sp2).unwrap();

    assert!(fix50.message("Logon").unwrap().admin);
    assert!(
        fix50
            .message("Logon")
            .unwrap()
            .body
            .contains(&Member::Field(1137)),
        "DefaultApplVerID"
    );
    assert_eq!(fix50.message_by_type("8").unwrap().name, "ExecutionReport");
    assert_eq!(fix50.field_by_tag(1137).unwrap().name, "DefaultApplVerID");
}

#[test]
fn components_flatten_into_nested_groups() {
    let fix44 = Dictionary::builtin(FixVersion::Fix44).unwrap();
    let order = fix44.message("NewOrderSingle").unwrap();

    let parties = order
        .body
        .iter()
        .find(|member| matches!(member, Member::Group { count: 453, .. }))
        .expect("Parties component brings NoPartyIDs (453)");
    assert_eq!(
        parties,
        &Member::Group {
            count: 453,
            entry: vec![
                Member::Field(448),
                Member::Field(447),
                Member::Field(452),
                Member::Group {
                    count: 802,
                    entry: vec![Member::Field(523), Member::Field(803)],
                },
            ],
        }
    );
}

/// Every diagnostic as `line:column: message`.
fn errors(xml: &str) -> Vec<String> {
    Dictionary::parse(xml)
        .expect_err("dictionary should be rejected")
        .diagnostics
        .iter()
        .map(|d| format!("{}:{}: {}", d.line.unwrap(), d.column.unwrap(), d.message))
        .collect()
}

#[test]
fn reports_every_broken_reference_with_its_position() {
    let xml = "\
<fix type='FIX' major='4' minor='4'>
 <header/>
 <messages>
  <message name='Order' msgtype='D' msgcat='app'>
   <field name='Price' required='N'/>
   <component name='Legs' required='N'/>
   <component name='Loop' required='N'/>
  </message>
 </messages>
 <trailer/>
 <components>
  <component name='Loop'>
   <component name='Loop' required='N'/>
  </component>
 </components>
 <fields>
  <field number='11' name='ClOrdID' type='STRING'/>
  <field number='11' name='OtherID' type='STRING'/>
  <field number='x' name='Bad' type='INT'/>
  <field name='NoNumber' type='INT'/>
 </fields>
</fix>";

    assert_eq!(
        errors(xml),
        [
            "18:3: tag 11 is defined twice: 'ClOrdID' and 'OtherID'",
            "19:3: field 'Bad' has number 'x', not a positive integer",
            "20:3: <field> is missing its 'number' attribute",
            "5:4: unknown field 'Price'",
            "6:4: unknown component 'Legs'",
            "13:4: component 'Loop' contains itself",
        ]
    );
}

#[test]
fn reports_malformed_xml_at_its_position() {
    assert_eq!(
        errors("<fix>\n  <fields>\n</fix>"),
        ["3:1: expected 'fields' tag, not 'fix'"]
    );
}

#[test]
fn a_broken_component_is_reported_once() {
    let xml = "\
<fix>
 <messages>
  <message name='A1' msgtype='1'><component name='Shared'/></message>
  <message name='A2' msgtype='2'><component name='Shared'/></message>
 </messages>
 <components>
  <component name='Shared'><field name='Missing'/></component>
 </components>
 <fields/>
</fix>";
    assert_eq!(errors(xml), ["7:28: unknown field 'Missing'"]);
}
