use super::*;

#[test]
fn a_path_names_its_file_from_the_folder_of_the_file_that_holds_it() {
    assert_eq!(
        relative("SKILL.md", "references/teams/a.md"),
        "references/teams/a.md"
    );
    assert_eq!(relative("SKILL.md", "SKILL.md"), "SKILL.md");
    assert_eq!(
        relative("references/teams/a.md", "references/roles.md"),
        "../roles.md"
    );
    assert_eq!(
        relative("references/teams/a.md", "SKILL.md"),
        "../../SKILL.md"
    );
    assert_eq!(
        relative("references/teams/a.md", "references/teams/b.md"),
        "b.md"
    );
}

#[test]
fn a_version_is_three_numbers_of_ascii_digits() {
    let parsed = PluginVersion::parse("1.20.3").unwrap();
    assert_eq!(parsed.to_string(), "1.20.3");
    assert_eq!(parsed.raised().to_string(), "1.20.4");
    for text in [
        "1.2", "1.2.3.4", "+1.0.0", "1.-2.3", "1..3", "v1.2.3", "1.2.٣", "",
    ] {
        assert_eq!(PluginVersion::parse(text), None, "{text:?}");
    }
}

#[test]
fn the_last_number_rises_by_one_without_bound_and_the_first_two_stay_as_written() {
    let raised = |text: &str| PluginVersion::parse(text).unwrap().raised().to_string();
    assert_eq!(
        raised("2.7.18446744073709551615"),
        "2.7.18446744073709551616"
    );
    assert_eq!(raised("2.7.99"), "2.7.100");
    assert_eq!(raised("01.007.009"), "01.007.010");
    assert_eq!(
        raised("2.7.99999999999999999999999"),
        "2.7.100000000000000000000000"
    );
}
