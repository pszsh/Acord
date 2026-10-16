use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::{parse_macro_input, ItemFn};

#[proc_macro_attribute]
pub fn seed(_roots: TokenStream, item: TokenStream) -> TokenStream {
    let claim = parse_macro_input!(item as ItemFn);
    quote! {
        #[allow(dead_code)]
        #[cfg_attr(test, test)]
        #claim
    }
    .into()
}

#[proc_macro_attribute]
pub fn breaks(claim: TokenStream, item: TokenStream) -> TokenStream {
    let breaking = parse_macro_input!(item as ItemFn);
    let name = breaking.sig.ident.clone();
    let checked = format_ident!("{}_must_come_out_false", name);
    let claimed = claim.to_string();
    quote! {
        #breaking

        #[allow(dead_code)]
        #[cfg_attr(test, test)]
        fn #checked() {
            if #name().is_ok() {
                panic!(
                    "the breaking case for {} passed, so there is nothing {} could get wrong",
                    #claimed, #claimed
                );
            }
        }
    }
    .into()
}
