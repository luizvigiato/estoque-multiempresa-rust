//! Estado da aplicacao (logica pura, sem UI).
pub mod erros;
pub mod formulario;
pub mod menu;
pub mod sessao;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tela {
    Configuracao,
    Login,
    /// Troca obrigatoria de senha (senha temporaria), antes do menu.
    Senha,
    Inicio,
    Empresa,
    Filiais,
    Produtos,
    Parceiros,
    Estoque,
    Notas,
    Transferencias,
    Colaboradores,
    Relatorios,
    Usuarios,
    Perfis,
    Auditoria,
    Sobre,
}
