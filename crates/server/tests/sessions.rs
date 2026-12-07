mod support;

/// A signed session must stop working once its user no longer exists (e.g. after a rename).
#[tokio::test]
async fn session_of_deleted_user_is_rejected() {
    let Some(t) = support::setup().await else {
        return;
    };
    let (s, b) = t.get("/api/auth/me").await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["username"], support::TEST_USER);
    assert_eq!(t.get("/api/tags").await.0, 200);

    sqlx::query("DELETE FROM users WHERE username = $1")
        .bind(support::TEST_USER)
        .execute(&t.pool)
        .await
        .unwrap();
    assert_eq!(t.get("/api/auth/me").await.0, 401);
    assert_eq!(t.get("/api/tags").await.0, 401);
}
