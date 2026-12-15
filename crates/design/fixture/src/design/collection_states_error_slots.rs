pub async fn load_customers(_query: String) -> Result<Vec<String>, String> {
    Err("Offline".into())
}
