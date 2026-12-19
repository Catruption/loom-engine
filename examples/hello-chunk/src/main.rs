use macroquad::prelude::{
    clear_background, color_u8, draw_text, get_time, next_frame, screen_height,
    Color, WHITE,
};
use prim_chunk::{BoxChunk, Chunk, SphereChunk};
use prim_core::TimeBase;
use prim_math::{Mat4, Vec3};
use prim_render::{RenderObject, RenderView};

const TICK_RATE: u32 = 60;

#[macroquad::main("hello-chunk")]
async fn main() {
    let mut time = TimeBase::new(TICK_RATE);
    let mut last = get_time();

    let box_chunk = Chunk::Box(BoxChunk::cube(1.0));
    let sphere_chunk = Chunk::Sphere(SphereChunk::new(0.75, 24, 16));

    let mut objects = [
        RenderObject {
            mesh: prim_render::mesh_from_chunk(&box_chunk.to_mesh()),
            position: Vec3::new(-1.5, 0.0, 0.0),
            rotation: Mat4::IDENTITY,
            scale: Vec3::ONE,
            surface_overlay: false,
            hardware_repeat: false,
        },
        RenderObject {
            mesh: prim_render::mesh_from_chunk(&sphere_chunk.to_mesh()),
            position: Vec3::new(1.5, 0.0, 0.0),
            rotation: Mat4::IDENTITY,
            scale: Vec3::ONE,
            surface_overlay: false,
            hardware_repeat: false,
        },
    ];

    let mut rot = 0.0_f32;

    loop {
        let now = get_time();
        let dt = now - last;
        last = now;

        let ticks = time.advance(dt as f64);
        rot += ticks as f32 * (1.0 / TICK_RATE as f32);

        objects[0].rotation = Mat4::from_rotation_y(rot);
        objects[1].rotation = Mat4::from_rotation_y(rot) * Mat4::from_rotation_x(rot * 0.7);

        clear_background(color_u8!(20, 20, 30, 255));

        let view = RenderView::perspective(
            Vec3::new(0.0, 1.5, 4.5),
                                           Vec3::ZERO,
                                           60.0,
        );
        prim_render::draw_frame(&view, &objects);

        draw_text(
            &format!(
                "tick: {} (interp {:.2})",
                     time.tick().0,
                     time.interpolation()
            ),
            10.0,
            screen_height() - 20.0,
                  24.0,
                  WHITE,
        );

        next_frame().await;
    }
}
