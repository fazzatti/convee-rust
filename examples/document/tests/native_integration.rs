use convee_document::{count_words, divide, normalize, reverse, summary};

#[test]
fn native_half_of_the_contract() {
    let input = "  Olá\t世界 🌍  ";
    assert_eq!(normalize(input.into()).unwrap(), "olá\t世界 🌍");
    assert_eq!(count_words(input.into()).unwrap(), 3);
    assert_eq!(summary(input.into()).unwrap(), 3);
    assert_eq!(divide((9, 3)).unwrap(), 3);
    assert_eq!(divide((9, 0)).unwrap_err().domain().unwrap(), "zero");
    assert_eq!(reverse(vec![1, 2]).unwrap(), vec![2, 1]);
}
