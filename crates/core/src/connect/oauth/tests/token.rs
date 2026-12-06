// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use super::counting;
use crate::connect::conv::{Auth, HeaderName, Piece, Request, Verb};
use crate::connect::oauth::{
    redeem_request, refresh_request, Client, Pkce, TokenError, UrlError, FORWARDING_PAGE,
};
use crate::connect::{Kind, Secret};

fn secret(text: &str) -> Secret {
    Secret::from_text(text).unwrap()
}

fn client<'a>(kind: Kind, client_secret: Option<&'a Secret>, tenant: &'a str) -> Client<'a> {
    Client {
        kind,
        client_id: "client-1",
        secret: client_secret,
        tenant,
        redirect_uri: FORWARDING_PAGE,
    }
}

fn body(request: &Request) -> String {
    let bytes: Vec<u8> = request
        .body()
        .pieces()
        .iter()
        .flat_map(|piece| piece.bytes().to_vec())
        .collect();
    String::from_utf8(bytes).unwrap()
}

fn secret_pieces(request: &Request) -> Vec<String> {
    request
        .body()
        .pieces()
        .iter()
        .filter_map(|piece| match piece {
            Piece::Secret(s) => Some(s.expose().to_owned()),
            Piece::Text(_) => None,
        })
        .collect()
}

#[test]
fn a_microsoft_code_is_redeemed_with_its_verifier_and_no_secret_for_a_public_client() {
    let pkce = Pkce::new(&mut counting(1));
    let request = redeem_request(
        &client(Kind::Microsoft, None, ""),
        &secret("the-code"),
        &pkce,
    )
    .unwrap();
    assert_eq!(request.verb, Verb::Post);
    assert_eq!(request.host.name(), "login.microsoftonline.com");
    assert_eq!(request.host.port(), 443);
    assert_eq!(request.path(), "/common/oauth2/v2.0/token");
    assert_eq!(request.auth, Auth::None);
    assert_eq!(
        request.header(HeaderName::ContentType),
        Some("application/x-www-form-urlencoded")
    );
    assert_eq!(request.header(HeaderName::Accept), Some("application/json"));
    assert_eq!(
        body(&request),
        format!(
            "grant_type=authorization_code&code=the-code&code_verifier={}&client_id=client-1&redirect_uri=https%3A%2F%2Fmicronota.io%2Fconnect%2F",
            pkce.verifier()
        )
    );
    assert!(!body(&request).contains("client_secret"));
}

#[test]
fn a_stored_secret_is_added_last() {
    let pkce = Pkce::from_bytes([5; 32]);
    let client_secret = secret("s3cr3t");
    let request = redeem_request(
        &client(Kind::Google, Some(&client_secret), ""),
        &secret("c"),
        &pkce,
    )
    .unwrap();
    assert_eq!(request.host.name(), "oauth2.googleapis.com");
    assert_eq!(request.path(), "/token");
    assert!(body(&request).ends_with("&client_secret=s3cr3t"));
}

#[test]
fn microsoft_uses_the_tenant_in_the_path() {
    let request =
        refresh_request(&client(Kind::Microsoft, None, "contoso.com"), &secret("r")).unwrap();
    assert_eq!(request.path(), "/contoso.com/oauth2/v2.0/token");
}

#[test]
fn a_refresh_names_the_token_and_the_client_and_no_scope() {
    let client_secret = secret("cs");
    let request = refresh_request(
        &client(Kind::Microsoft, Some(&client_secret), ""),
        &secret("refresh-1"),
    )
    .unwrap();
    assert_eq!(
        body(&request),
        "grant_type=refresh_token&refresh_token=refresh-1&client_id=client-1&client_secret=cs"
    );
}

#[test]
fn secrets_are_pieces_of_their_own_and_encoded() {
    let pkce = Pkce::from_bytes([5; 32]);
    let request = redeem_request(
        &client(Kind::Google, Some(&secret("a b&c")), ""),
        &secret("4/0A+x=="),
        &pkce,
    )
    .unwrap();
    assert_eq!(
        secret_pieces(&request),
        ["4%2F0A%2Bx%3D%3D", pkce.verifier(), "a%20b%26c"]
    );
}

#[test]
fn no_secret_is_in_the_path_or_a_header() {
    let pkce = Pkce::from_bytes([5; 32]);
    let client_secret = secret("hunter2-secret");
    let request = redeem_request(
        &client(Kind::Google, Some(&client_secret), ""),
        &secret("code-123"),
        &pkce,
    )
    .unwrap();
    let mut outside = request.path().to_owned();
    outside.push_str(&request.url());
    for (_, value) in request.headers() {
        outside.push_str(value);
    }
    for hidden in ["hunter2-secret", "code-123", pkce.verifier()] {
        assert!(!outside.contains(hidden));
    }
    for piece in request.body().pieces() {
        if let Piece::Text(text) = piece {
            for hidden in ["hunter2-secret", "code-123", pkce.verifier()] {
                assert!(!text.contains(hidden), "a secret is in a text piece");
            }
        }
    }
}

#[test]
fn what_cannot_be_asked_is_refused() {
    let pkce = Pkce::from_bytes([5; 32]);
    let code = secret("c");
    let refused = |client: Client| redeem_request(&client, &code, &pkce).err();
    assert_eq!(
        refused(client(Kind::CalDav, None, "")),
        Some(TokenError::Setup(UrlError::NotOauth))
    );
    assert_eq!(
        refused(client(Kind::Microsoft, None, "../x")),
        Some(TokenError::Setup(UrlError::Tenant))
    );
    let mut bad = client(Kind::Google, None, "");
    bad.client_id = "";
    assert_eq!(refused(bad), Some(TokenError::Setup(UrlError::ClientId)));
    let mut bad = client(Kind::Google, None, "");
    bad.redirect_uri = "javascript:x";
    assert_eq!(refused(bad), Some(TokenError::Setup(UrlError::Redirect)));
}

#[test]
fn a_secret_over_the_limit_once_encoded_is_a_failure() {
    let pkce = Pkce::from_bytes([5; 32]);
    let long = secret(&"/".repeat(2_000));
    assert_eq!(
        redeem_request(&client(Kind::Google, None, ""), &long, &pkce).err(),
        Some(TokenError::TooLong)
    );
    let fits = secret(&"a".repeat(4_096));
    assert!(refresh_request(&client(Kind::Google, None, ""), &fits).is_ok());
    assert_eq!(
        refresh_request(&client(Kind::Google, None, ""), &long).err(),
        Some(TokenError::TooLong)
    );
}

#[test]
fn googles_take_back_carries_the_token_as_a_piece_of_its_own_and_microsoft_has_none() {
    use crate::connect::oauth::{revoke_request, Revoke};
    let token = secret("1//refresh token+/=");
    let request = revoke_request(&token).unwrap();
    assert_eq!(request.host.name(), "oauth2.googleapis.com");
    assert_eq!(request.path(), "/revoke");
    assert_eq!(request.verb, Verb::Post);
    assert_eq!(request.auth, Auth::None);
    assert_eq!(body(&request), "token=1%2F%2Frefresh%20token%2B%2F%3D");
    assert_eq!(secret_pieces(&request), ["1%2F%2Frefresh%20token%2B%2F%3D"]);
    assert!(Revoke::new(Kind::Google, &token).is_some());
    assert!(Revoke::new(Kind::Microsoft, &token).is_none());
    assert!(Revoke::new(Kind::CalDav, &token).is_none());
}
